//! A five-field cron subset for schedules, read by a parser of its own: minute hour day-of-month month day-of-week, in
//! local time. Each field is `*`, a number, a range `a-b`, a list `a,b-c`, or any of those with a step (`*/15`,
//! `10-40/5`); a month is a number 1-12 or `jan`..`dec`, a weekday 0-7 (0 and 7 are Sunday) or `sun`..`sat`, in any
//! case. When both day-of-month and day-of-week are restricted (neither starts with `*`) a day matches when either
//! does; when one is `*`, only the other counts.
//!
//! Local time and its daylight-saving changes: a time of day that does not exist that day (the hour skipped in
//! spring) is not run that day, the next time the cron names is taken; a time that happens twice (the hour repeated
//! in autumn) runs once, at its first, which for a cron several times an hour (`*/30`, `0 * * * *`) means the second pass
//! through that hour is skipped too. The zone is a [`Zone`], so a test can give it one with changes of its own.

#[cfg(test)]
use chrono::Timelike as _;
use chrono::{Datelike as _, NaiveDate};

/// How a place's clock stands from the UTC one.
pub trait Zone {
    /// Seconds its local time is ahead of UTC at that instant (seconds since 1970).
    fn offset(&self, utc: i64) -> i64;
}

/// This computer's zone.
pub struct Local;

impl Zone for Local {
    fn offset(&self, utc: i64) -> i64 {
        use chrono::{Offset as _, TimeZone as _};
        chrono::Local.timestamp_opt(utc, 0).single().map_or(0, |t| i64::from(t.offset().fix().local_minus_utc()))
    }
}

/// A cron read: the values each field allows, one bit each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minute: u64,
    hour: u32,
    dom: u32,
    month: u16,
    dow: u8,
    dom_star: bool,
    dow_star: bool,
}

const NAMES: [&str; 5] = ["minute", "hour", "day of month", "month", "day of week"];
const RANGE: [(u32, u32); 5] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)];
const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// One value of field `f` (0..5): a number or a name.
fn value(f: usize, w: &str) -> Result<u32, String> {
    let (lo, hi) = RANGE[f];
    let lower = w.to_ascii_lowercase();
    let named = match f {
        3 => MONTHS.iter().position(|m| *m == lower).map(|i| i as u32 + 1),
        4 => DAYS.iter().position(|d| *d == lower).map(|i| i as u32),
        _ => None,
    };
    let n = match named {
        Some(n) => n,
        None if !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()) => {
            w.parse::<u32>().map_err(|_| format!("{w} is not a number"))?
        }
        None => {
            let names = match f {
                3 => " or a name (jan..dec)",
                4 => " or a name (sun..sat)",
                _ => "",
            };
            return Err(format!("{w:?} is not a number{names}"));
        }
    };
    if n < lo || n > hi {
        return Err(format!("{n} is out of {lo}-{hi}"));
    }
    Ok(n)
}

/// The bits a field allows.
fn field(f: usize, text: &str) -> Result<u64, String> {
    let (lo, hi) = RANGE[f];
    let mut bits = 0u64;
    for part in text.split(',') {
        if part.is_empty() {
            return Err("an empty item in the list".into());
        }
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => {
                let n = s
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("the step {s:?} is not a number above 0"))?;
                (r, Some(n))
            }
            None => (part, None),
        };
        let (a, b) = if range == "*" {
            (lo, if f == 4 { 6 } else { hi })
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (value(f, a)?, value(f, b)?);
            if a > b {
                return Err(format!("the range {range} runs backwards"));
            }
            (a, b)
        } else {
            let a = value(f, range)?;
            if step.is_some() {
                return Err(format!("a step goes with * or a range ({range}/{} is neither)", step.unwrap_or(0)));
            }
            (a, a)
        };
        let mut n = a;
        while n <= b {
            bits |= 1 << n;
            n = match n.checked_add(step.unwrap_or(1)) {
                Some(next) => next,
                None => break,
            };
        }
    }
    Ok(bits)
}

impl Cron {
    /// A cron read from its text, or which field is wrong and how.
    pub fn parse(text: &str) -> Result<Cron, String> {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.len() != 5 {
            let hint = if text.trim_start().starts_with('@') { " (the @daily kind of words are not read)" } else { "" };
            return Err(format!(
                "a cron has five fields (minute hour day-of-month month day-of-week), not {}{hint}",
                words.len()
            ));
        }
        let mut bits = [0u64; 5];
        for (f, w) in words.iter().enumerate() {
            bits[f] = field(f, w).map_err(|e| format!("cron field {} ({}): {e}", f + 1, NAMES[f]))?;
        }
        // 7 is Sunday too.
        let dow = ((bits[4] & 0x7f) | (bits[4] >> 7 & 1)) as u8;
        Ok(Cron {
            minute: bits[0],
            hour: bits[1] as u32,
            dom: bits[2] as u32,
            month: bits[3] as u16,
            dow,
            dom_star: words[2].starts_with('*'),
            dow_star: words[4].starts_with('*'),
        })
    }

    fn day(&self, d: NaiveDate) -> bool {
        if self.month >> d.month() & 1 == 0 {
            return false;
        }
        let dom = self.dom >> d.day() & 1 == 1;
        let dow = self.dow >> d.weekday().num_days_from_sunday() & 1 == 1;
        match (self.dom_star, self.dow_star) {
            (false, false) => dom || dow,
            (false, true) => dom,
            (true, false) => dow,
            (true, true) => true,
        }
    }

    /// The first time after `after` (seconds since 1970) it runs at in `zone`, or none when it never does (the 31st
    /// of February). Looks nine years ahead, which holds a 29th of February.
    pub fn next_after(&self, after: i64, zone: &dyn Zone) -> Option<i64> {
        let local = chrono::DateTime::from_timestamp(after.checked_add(zone.offset(after))?, 0)?.naive_utc();
        let mut day = local.date();
        for _ in 0..9 * 366 {
            if self.day(day) {
                for h in (0..24).filter(|h| self.hour >> h & 1 == 1) {
                    for m in (0..60).filter(|m| self.minute >> m & 1 == 1) {
                        if let Some(t) = at(day, h, m, zone)
                            && t > after
                        {
                            return Some(t);
                        }
                    }
                }
            }
            day = day.succ_opt()?;
        }
        None
    }
}

/// The instant of a local time, when there is one: its first, when it happens twice; none when it does not happen.
fn at(day: NaiveDate, h: u32, m: u32, zone: &dyn Zone) -> Option<i64> {
    let wall = day.and_hms_opt(h, m, 0)?.and_utc().timestamp();
    // Changes of a clock are more than a day apart: the offsets a couple of days either side are those it may have.
    let (before, after) = (zone.offset(wall - 2 * 86_400), zone.offset(wall + 2 * 86_400));
    [before, after]
        .into_iter()
        .map(|o| (wall - o, o))
        .filter(|(utc, o)| zone.offset(*utc) == *o)
        .map(|(utc, _)| utc)
        .min()
}

/// An instant in the zone's local words, for the tests' tables.
#[cfg(test)]
fn local_words(t: i64, zone: &dyn Zone) -> String {
    let n = chrono::DateTime::from_timestamp(t + zone.offset(t), 0).expect("time").naive_utc();
    format!("{} {:02}:{:02}", n.date(), n.hour(), n.minute())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zone like New York's in 2026: UTC-5, and UTC-4 from 2026-03-08 07:00 UTC to 2026-11-01 06:00 UTC.
    struct Ny;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        NaiveDate::from_ymd_opt(y, mo, d).expect("date").and_hms_opt(h, mi, 0).expect("time").and_utc().timestamp()
    }

    impl Zone for Ny {
        fn offset(&self, t: i64) -> i64 {
            if t >= utc(2026, 3, 8, 7, 0) && t < utc(2026, 11, 1, 6, 0) { -4 * 3600 } else { -5 * 3600 }
        }
    }

    struct Fixed(i64);

    impl Zone for Fixed {
        fn offset(&self, _: i64) -> i64 {
            self.0
        }
    }

    fn next(cron: &str, after: i64, zone: &dyn Zone) -> String {
        let c = Cron::parse(cron).expect(cron);
        c.next_after(after, zone).map_or("never".to_string(), |t| local_words(t, zone))
    }

    #[test]
    fn the_parser_table() {
        for good in [
            "* * * * *",
            "0 9 * * 1-5",
            "*/15 * * * *",
            "0,30 8-18/2 1,15 * *",
            "5 4 * jan,Jul mon-fri",
            "0 0 * * 7",
            "0 0 * * 0",
            "0 0 * * 5-7",
            "10-40/5 * * * *",
            "  0   9  *  *  SUN ",
            "59 23 31 12 6",
        ] {
            Cron::parse(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        assert_eq!(Cron::parse("0 0 * * 7"), Cron::parse("0 0 * * 0"), "7 is Sunday");
        assert_eq!(Cron::parse("0 0 * * 5-7"), Cron::parse("0 0 * * 5,6,0"));
        assert_eq!(Cron::parse("0 0 * * *"), Cron::parse("0 0 * * */1"));
        // A huge step runs the start of its range only, and never overflows.
        for (text, bits) in [("1-59/4294967295", 1u64 << 1), ("5-6/4294967295", 1 << 5), ("*/4294967295", 1)] {
            let c = Cron::parse(&format!("{text} * * * *")).expect(text);
            assert_eq!(c.minute, bits, "{text}");
        }
        for (bad, says) in [
            ("", "five fields"),
            ("0 9 * *", "day-of-week), not 4"),
            ("0 9 * * * *", "day-of-week), not 6"),
            ("@daily", "@daily"),
            ("60 * * * *", "field 1 (minute): 60 is out of 0-59"),
            ("* 24 * * *", "field 2 (hour): 24 is out of 0-23"),
            ("* * 0 * *", "field 3 (day of month): 0 is out of 1-31"),
            ("* * 32 * *", "field 3 (day of month): 32"),
            ("* * * 13 *", "field 4 (month): 13 is out of 1-12"),
            ("* * * foo *", "field 4 (month)"),
            ("* * * * 8", "field 5 (day of week): 8 is out of 0-7"),
            ("* * * * mox", "field 5 (day of week)"),
            ("*/0 * * * *", "field 1 (minute): the step"),
            ("*/x * * * *", "field 1 (minute): the step"),
            ("5/10 * * * *", "field 1 (minute): a step goes with"),
            ("30-10 * * * *", "field 1 (minute): the range 30-10 runs backwards"),
            ("1,,2 * * * *", "field 1 (minute): an empty item"),
            ("* * * jan-x *", "field 4 (month)"),
            ("-5 * * * *", "field 1 (minute)"),
            ("1.5 * * * *", "field 1 (minute)"),
            ("99999999999999999999 * * * *", "field 1 (minute)"),
        ] {
            let e = Cron::parse(bad).expect_err(bad);
            assert!(e.contains(says), "{bad:?}: {e}");
        }
    }

    #[test]
    fn the_next_run_table_in_a_zone_without_changes() {
        let z = Fixed(2 * 3600);
        let t = |y, mo, d, h, mi| utc(y, mo, d, h, mi) - 2 * 3600; // local time to instant
        for (cron, after, want) in [
            ("0 9 * * 1-5", t(2026, 12, 17, 9, 0), "2026-12-18 09:00"), // Thursday 9:00 itself is not after
            ("0 9 * * 1-5", t(2026, 12, 17, 8, 59), "2026-12-17 09:00"),
            ("0 9 * * 1-5", t(2026, 12, 18, 9, 0), "2026-12-21 09:00"), // Friday, then Monday
            ("*/15 * * * *", t(2026, 12, 17, 10, 7), "2026-12-17 10:15"),
            ("*/15 * * * *", t(2026, 12, 17, 23, 50), "2026-12-18 00:00"),
            ("* * * * *", t(2026, 12, 31, 23, 59), "2027-01-01 00:00"),
            ("0 0 1 * *", t(2026, 12, 17, 0, 0), "2027-01-01 00:00"),
            ("30 4 * feb *", t(2026, 12, 17, 0, 0), "2027-02-01 04:30"),
            ("0 0 29 2 *", t(2026, 12, 17, 0, 0), "2028-02-29 00:00"), // the leap day
            ("0 0 31 2 *", t(2026, 12, 17, 0, 0), "never"),
            ("0 0 31 * *", t(2026, 1, 31, 0, 0), "2026-03-31 00:00"), // no 31st in February
            ("0 12 * * sun", t(2026, 12, 17, 0, 0), "2026-12-20 12:00"),
            ("0 12 * * 7", t(2026, 12, 17, 0, 0), "2026-12-20 12:00"),
            ("0 0,12 * * *", t(2026, 12, 17, 0, 0), "2026-12-17 12:00"),
            // Both day fields restricted: either one. The 1st, or a Monday.
            ("0 0 1 * 1", t(2026, 12, 17, 12, 0), "2026-12-21 00:00"),
            ("0 0 1 * 1", t(2026, 12, 29, 12, 0), "2027-01-01 00:00"),
            // `*/2` starts with a star: only the other field counts.
            ("0 0 */2 * 1", t(2026, 12, 17, 12, 0), "2026-12-21 00:00"),
            ("0 0 13 * fri", t(2026, 12, 1, 0, 0), "2026-12-04 00:00"),
        ] {
            assert_eq!(next(cron, after, &z), want, "{cron} after {}", local_words(after, &z));
        }
    }

    #[test]
    fn a_time_that_does_not_exist_is_skipped_and_a_repeated_one_runs_once() {
        let z = Ny;
        let t = |y, mo, d, h, mi| utc(y, mo, d, h, mi);
        // Spring: on 2026-03-08 the clock goes from 02:00 to 03:00 (07:00 UTC). 02:30 does not exist that day.
        assert_eq!(next("30 2 * * *", t(2026, 3, 7, 12, 0), &z), "2026-03-09 02:30");
        assert_eq!(next("30 2 * * *", t(2026, 3, 6, 12, 0), &z), "2026-03-07 02:30");
        assert_eq!(next("0 2 * * *", t(2026, 3, 8, 5, 0), &z), "2026-03-09 02:00");
        // Its neighbours still run, at their own instants: 01:59 EST and 03:00 EDT are a minute apart.
        assert_eq!(next("59 1 * * *", t(2026, 3, 7, 12, 0), &z), "2026-03-08 01:59");
        assert_eq!(next("0 3 * * *", t(2026, 3, 8, 6, 59), &z), "2026-03-08 03:00");
        assert_eq!(Ny.offset(utc(2026, 3, 8, 7, 0)) - Ny.offset(utc(2026, 3, 8, 6, 59)), 3600);
        // Every 30 minutes over the jump: nothing from 02:00 to 02:59, and the next at 03:00.
        assert_eq!(next("*/30 * * * *", t(2026, 3, 8, 6, 30), &z), "2026-03-08 03:00");
        // Autumn: on 2026-11-01 01:00-01:59 happens twice (05:00 to 07:00 UTC). 01:30 runs once, at its first.
        let first = Cron::parse("30 1 * * *").expect("cron").next_after(t(2026, 10, 31, 12, 0), &z).expect("t");
        assert_eq!(first, t(2026, 11, 1, 5, 30), "its first (EDT)");
        assert_eq!(next("30 1 * * *", first, &z), "2026-11-02 01:30", "not again an hour later");
        assert_eq!(next("30 1 * * *", t(2026, 11, 1, 5, 45), &z), "2026-11-02 01:30");
        // A time after the repeated hour is an hour later by the clock of the instants.
        assert_eq!(next("30 2 * * *", t(2026, 10, 31, 12, 0), &z), "2026-11-01 02:30");
        assert_eq!(
            Cron::parse("30 2 * * *").expect("cron").next_after(t(2026, 10, 31, 12, 0), &z),
            Some(t(2026, 11, 1, 7, 30))
        );
        // Sub-hourly in autumn: the repeated hour runs once, at its first, so the second 01:xx hour is skipped.
        assert_eq!(next("*/30 * * * *", t(2026, 11, 1, 5, 30), &z), "2026-11-01 02:00");
        // A cron never runs twice in under a minute, nor goes back in time, over the whole year.
        let c = Cron::parse("*/20 1-3 * * *").expect("cron");
        let end = t(2027, 1, 1, 0, 0);
        let mut at = t(2026, 1, 1, 0, 0);
        while at < end {
            let n = c.next_after(at, &z).expect("next");
            assert!(n >= at + 60, "{} then {}", local_words(at, &z), local_words(n, &z));
            at = n;
        }
    }

    #[test]
    fn a_zone_of_this_computer_is_read_without_trouble() {
        let c = Cron::parse("*/5 * * * *").expect("cron");
        let now = 1_800_000_000;
        let n = c.next_after(now, &Local).expect("next");
        assert!(n > now && n - now <= 300);
    }
}
