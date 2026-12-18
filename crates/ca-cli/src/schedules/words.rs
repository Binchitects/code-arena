//! A schedule's timing in plain words: "every weekday at 9" read as a cron, a cron said back as words, and the times it
//! comes next. For the forms (the IDE's, the page's) and `code-arena schedule when`; the schedule itself keeps the cron.
//!
//! What is read: `every N minutes`, `every N hours`, `every hour`; a day part (`every day`, `daily`, `every weekday`,
//! `every weekend`, `every monday`, `every monday and friday`, `monday to friday`); a time of day (`at 9`, `at 9:30`,
//! `at 6pm`, `at 18:00`, `at noon`, `at midnight`, `at 9 and 17`); and the day of the month (`on the 1st`, `on the
//! 15th of every month`, `monthly`). The weekend is Saturday and Sunday, and the week's days are the ones of the
//! Gregorian calendar a cron has: there is no word for a day of a Jalali month.

use super::cron::{Cron, Local, Zone};

/// A reading of the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub cron: String,
    pub words: String,
}

const DAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

/// One day named in full or by its three letters ("mon"), as 0..=6 with Sunday 0.
fn day_of(w: &str) -> Option<u32> {
    let w = w.trim_end_matches(['s', ',']);
    let w = if w == "thur" || w == "thurs" { "thu" } else { w };
    DAYS.iter().position(|d| *d == w || (w.len() == 3 && d.starts_with(w))).map(|i| i as u32)
}

/// A time of day: `9`, `9:30`, `18:00`, `6pm`, `6:15 pm`, `noon`, `midnight`; the words after it that it took.
fn time_of(words: &[&str]) -> Option<((u32, u32), usize)> {
    let first = *words.first()?;
    match first {
        "noon" => return Some(((12, 0), 1)),
        "midnight" => return Some(((0, 0), 1)),
        _ => {}
    }
    let (body, mut pm) = match first.strip_suffix("pm") {
        Some(b) => (b, Some(true)),
        None => match first.strip_suffix("am") {
            Some(b) => (b, Some(false)),
            None => (first, None),
        },
    };
    let mut used = 1;
    if pm.is_none()
        && let Some(w) = words.get(1)
        && matches!(*w, "am" | "pm")
    {
        pm = Some(*w == "pm");
        used = 2;
    }
    let (h, m) = match body.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        Some(_) => return None,
        None => (body.parse::<u32>().ok()?, 0),
    };
    let h = match pm {
        Some(true) if (1..=12).contains(&h) => h % 12 + 12,
        Some(false) if (1..=12).contains(&h) => h % 12,
        Some(_) => return None,
        None => h,
    };
    (h < 24 && m < 60).then_some(((h, m), used))
}

/// The day of the month in "the 1st", "15th", "first": 1..=31.
fn ordinal(w: &str) -> Option<u32> {
    let w = w.trim_end_matches(',');
    if w == "first" {
        return Some(1);
    }
    if w == "last" {
        return None;
    }
    let digits: String = w.chars().take_while(char::is_ascii_digit).collect();
    let rest = &w[digits.len()..];
    if !matches!(rest, "" | "st" | "nd" | "rd" | "th") {
        return None;
    }
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

/// A list of weekdays as a cron field, in order, runs of three or more as ranges (`1-5`).
fn dow_field(days: &[u32]) -> String {
    let mut d: Vec<u32> = days.to_vec();
    d.sort_unstable();
    d.dedup();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < d.len() {
        let mut j = i;
        while j + 1 < d.len() && d[j + 1] == d[j] + 1 {
            j += 1;
        }
        if j - i >= 2 {
            parts.push(format!("{}-{}", d[i], d[j]));
        } else {
            parts.extend(d[i..=j].iter().map(u32::to_string));
        }
        i = j + 1;
    }
    parts.join(",")
}

/// The text read as a timing, or why not.
pub fn parse(text: &str) -> Result<Said, String> {
    let lower = text.to_lowercase().replace([',', '.'], " ");
    let words: Vec<&str> =
        lower.split_whitespace().filter(|w| !matches!(*w, "the" | "of" | "on" | "each" | "every")).collect();
    let said = || {
        format!(
            "Not understood: {text:?}. Try \"every weekday at 9\", \"every 15 minutes\", \"every monday and friday at 18:30\" or \"on the 1st at 8\"."
        )
    };
    if words.is_empty() {
        return Err(said());
    }
    // Every N minutes / hours (or one).
    let unit_at = words.iter().position(|w| matches!(*w, "minute" | "minutes" | "min" | "mins" | "hour" | "hours"));
    if let Some(u) = unit_at {
        let n = match u {
            0 => Some(1),
            1 => words[0].parse::<u32>().ok(),
            _ => None,
        };
        let n = n.filter(|n| *n > 0).ok_or_else(said)?;
        if words.len() != u + 1 {
            return Err(said());
        }
        let minutes = words[u].starts_with("min");
        return Ok(match (minutes, n) {
            (true, n) if n < 60 => {
                let cron = if n == 1 { "* * * * *".to_string() } else { format!("*/{n} * * * *") };
                let words = if n == 1 { "every minute".to_string() } else { format!("every {n} minutes") };
                Said { cron, words }
            }
            (false, n) if n < 24 => {
                let cron = if n == 1 { "0 * * * *".to_string() } else { format!("0 */{n} * * *") };
                let words = if n == 1 { "every hour".to_string() } else { format!("every {n} hours") };
                Said { cron, words }
            }
            _ => return Err(format!("{text:?}: use minutes up to 59 and hours up to 23; for longer, name the days.")),
        });
    }
    let (mut days, mut dom): (Option<String>, Option<u32>) = (None, None);
    let mut times: Vec<(u32, u32)> = Vec::new();
    let mut named: Vec<u32> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        match w {
            "at" | "and" | "or" | "around" | "from" => {
                i += 1;
                continue;
            }
            "day" | "daily" => days = Some("*".into()),
            "weekday" | "weekdays" => days = Some("1-5".into()),
            "weekend" | "weekends" => days = Some("0,6".into()),
            "month" | "monthly" => {
                dom.get_or_insert(1);
            }
            "week" | "weekly" => {
                if days.is_none() && named.is_empty() {
                    named.push(1);
                }
            }
            "to" | "through" | "until" | "-" => {
                let (a, b) = (named.last().copied(), words.get(i + 1).and_then(|n| day_of(n)));
                let (a, b) = (a.ok_or_else(said)?, b.ok_or_else(said)?);
                named.pop();
                let mut d = a;
                loop {
                    named.push(d);
                    if d == b {
                        break;
                    }
                    d = (d + 1) % 7;
                }
                i += 1;
            }
            _ => {
                if let Some(d) = day_of(w) {
                    named.push(d);
                } else if let Some((t, used)) = time_of(&words[i..]).filter(|_| {
                    !w.contains(char::is_alphabetic)
                        || w.ends_with("am")
                        || w.ends_with("pm")
                        || matches!(w, "noon" | "midnight")
                }) {
                    times.push(t);
                    i += used;
                    continue;
                } else if let Some(d) = ordinal(w).filter(|_| w.contains(char::is_alphabetic)) {
                    dom = Some(d);
                } else {
                    return Err(said());
                }
            }
        }
        i += 1;
    }
    if !named.is_empty() {
        days = Some(dow_field(&named));
    }
    let (minute, hour) = match times.as_slice() {
        [] => ("0".to_string(), "9".to_string()),
        [(h, m)] => (m.to_string(), h.to_string()),
        many if many.iter().all(|(_, m)| *m == many[0].1) => {
            (many[0].1.to_string(), many.iter().map(|(h, _)| h.to_string()).collect::<Vec<_>>().join(","))
        }
        _ => return Err("Several times of day must share their minutes (9:30 and 17:30).".into()),
    };
    if days.is_none() && dom.is_none() {
        return Err(said());
    }
    let (dom, dow) = (dom.map_or("*".to_string(), |d| d.to_string()), days.unwrap_or_else(|| "*".into()));
    let cron = format!("{minute} {hour} {dom} * {dow}");
    Cron::parse(&cron).map_err(|e| format!("{text:?} gives the cron {cron}, which is not valid: {e}"))?;
    Ok(Said { words: describe(&cron).unwrap_or_else(|| format!("cron \"{cron}\"")), cron })
}

fn clock(h: u32, m: u32) -> String {
    format!("{h:02}:{m:02}")
}

/// A cron said in words, when it is one of the plain shapes the helper reads (a few times of day on some days, or a
/// step of minutes or hours); none for the rest, which are shown as the cron.
pub fn describe(cron: &str) -> Option<String> {
    let f: Vec<&str> = cron.split_whitespace().collect();
    let [min, hour, dom, month, dow] = f.as_slice() else { return None };
    if *month != "*" {
        return None;
    }
    match (*min, *hour, *dom, *dow) {
        ("*", "*", "*", "*") => return Some("every minute".into()),
        ("0", "*", "*", "*") => return Some("every hour".into()),
        (m, "*", "*", "*") => {
            return m.strip_prefix("*/").and_then(|n| n.parse::<u32>().ok()).map(|n| format!("every {n} minutes"));
        }
        ("0", h, "*", "*") if h.starts_with("*/") => {
            return h.strip_prefix("*/").and_then(|n| n.parse::<u32>().ok()).map(|n| format!("every {n} hours"));
        }
        _ => {}
    }
    let m: u32 = min.parse().ok()?;
    let times: Vec<String> = hour
        .split(',')
        .map(|h| h.parse::<u32>().ok().filter(|h| *h < 24).map(|h| clock(h, m)))
        .collect::<Option<_>>()?;
    let at = times.join(" and ");
    let day = match (*dom, *dow) {
        ("*", "*") => "every day".to_string(),
        ("*", "1-5") => "every weekday".to_string(),
        ("*", "0,6") => "every weekend".to_string(),
        ("*", d) => {
            let mut names = Vec::new();
            for part in d.split(',') {
                if let Some((a, b)) = part.split_once('-') {
                    let (a, b): (usize, usize) = (a.parse().ok()?, b.parse().ok()?);
                    if a > b || b > 6 {
                        return None;
                    }
                    names.push(format!("{} to {}", DAYS[a], DAYS[b]));
                } else {
                    names.push(DAYS[part.parse::<usize>().ok()? % 7].to_string());
                }
            }
            format!("every {}", names.join(" and "))
        }
        (d, "*") => {
            let d: u32 = d.parse().ok().filter(|d| (1..=31).contains(d))?;
            format!("on day {d} of every month")
        }
        _ => return None,
    };
    Some(format!("{day} at {at}"))
}

/// The next `n` times a cron comes after `from` (seconds since 1970), in this computer's zone.
pub fn next_times(cron: &str, from: i64, n: usize) -> Result<Vec<i64>, String> {
    next_times_in(cron, from, n, &Local)
}

pub fn next_times_in(cron: &str, from: i64, n: usize, zone: &dyn Zone) -> Result<Vec<i64>, String> {
    let c = Cron::parse(cron)?;
    let mut out = Vec::new();
    let mut at = from;
    while out.len() < n {
        match c.next_after(at, zone) {
            Some(t) => {
                out.push(t);
                at = t;
            }
            None => break,
        }
    }
    if out.is_empty() { Err(format!("the cron {cron:?} never comes")) } else { Ok(out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cron(text: &str) -> String {
        parse(text).unwrap_or_else(|e| panic!("{text}: {e}")).cron
    }

    #[test]
    fn plain_words_become_crons() {
        assert_eq!(cron("every weekday at 9"), "0 9 * * 1-5");
        assert_eq!(cron("Every weekday at 9:30am"), "30 9 * * 1-5");
        assert_eq!(cron("daily at 6pm"), "0 18 * * *");
        assert_eq!(cron("every day at 18:15"), "15 18 * * *");
        assert_eq!(cron("every monday and friday at 8"), "0 8 * * 1,5");
        assert_eq!(cron("every monday to friday at noon"), "0 12 * * 1-5");
        assert_eq!(cron("every weekend at 10"), "0 10 * * 0,6");
        assert_eq!(cron("every sunday at midnight"), "0 0 * * 0");
        assert_eq!(cron("every 15 minutes"), "*/15 * * * *");
        assert_eq!(cron("every hour"), "0 * * * *");
        assert_eq!(cron("every 2 hours"), "0 */2 * * *");
        assert_eq!(cron("on the 1st at 8"), "0 8 1 * *");
        assert_eq!(cron("on the 15th of every month at 9:30"), "30 9 15 * *");
        assert_eq!(cron("every weekday at 9 and 17"), "0 9,17 * * 1-5");
        assert_eq!(cron("every weekday at 12am"), "0 0 * * 1-5");
        assert_eq!(cron("every weekday at 12pm"), "0 12 * * 1-5");
        assert_eq!(cron("every wed, sat at 7"), "0 7 * * 3,6");
    }

    #[test]
    fn what_is_not_understood_is_said_and_never_guessed() {
        for bad in [
            "",
            "sometimes",
            "every weekday at 25",
            "every 0 minutes",
            "every 90 minutes",
            "every weekday at 9:5",
            "every blursday at 9",
            "at 9",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse("every weekday at 9:30 and 10:45").is_err(), "different minutes cannot share a cron field");
    }

    #[test]
    fn a_cron_is_said_back_in_words_when_it_is_a_plain_one() {
        assert_eq!(describe("0 9 * * 1-5").as_deref(), Some("every weekday at 09:00"));
        assert_eq!(describe("30 18 * * *").as_deref(), Some("every day at 18:30"));
        assert_eq!(describe("0 8 * * 1,5").as_deref(), Some("every monday and friday at 08:00"));
        assert_eq!(describe("0 9,17 * * 1-5").as_deref(), Some("every weekday at 09:00 and 17:00"));
        assert_eq!(describe("*/15 * * * *").as_deref(), Some("every 15 minutes"));
        assert_eq!(describe("0 8 1 * *").as_deref(), Some("on day 1 of every month at 08:00"));
        assert_eq!(describe("0 9 * 3 1"), None);
        assert_eq!(describe("0-5 9 * * *"), None);
        assert_eq!(parse("every weekday at 9").expect("read").words, "every weekday at 09:00");
    }

    #[test]
    fn the_next_times_follow_the_cron() {
        // 2026-12-18 is a Friday: the next weekdays at 9 are that Monday, Tuesday, Wednesday.
        let from = chrono::NaiveDate::from_ymd_opt(2026, 12, 18)
            .expect("ok")
            .and_hms_opt(10, 0, 0)
            .expect("ok")
            .and_utc()
            .timestamp();
        struct Utc;
        impl Zone for Utc {
            fn offset(&self, _: i64) -> i64 {
                0
            }
        }
        let t = next_times_in("0 9 * * 1-5", from, 3, &Utc).expect("times");
        let days: Vec<String> = t
            .iter()
            .map(|t| chrono::DateTime::from_timestamp(*t, 0).expect("ok").format("%a %d %H:%M").to_string())
            .collect();
        assert_eq!(days, ["Mon 21 09:00", "Tue 22 09:00", "Wed 23 09:00"]);
        assert!(next_times("0 0 31 2 *", from, 3).is_err(), "a day February does not have");
    }
}
