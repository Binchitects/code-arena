//! What the PET's box is asked that needs no model: what runs, what waits, stop, remind me. Only a whole line that says
//! exactly that is taken, in English or Persian; everything else is a question for the model.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

/// What a line asks of the program itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Runs,
    Waits,
    /// Stop; what is named, empty when nothing is.
    Stop(String),
    /// The words after "remind me", to be read by [`reminder`].
    Remind(String),
    Reminders,
}

const RUNS: &[&str] = &[
    "status",
    "jobs",
    "what runs",
    "whats running",
    "what is running",
    "what is running now",
    "whats running now",
    "what is at work",
    "whats at work",
    "what are you doing",
    "what is it doing",
    "whats going on",
    "what is going on",
    "وضعیت",
    "وضعیت چیه",
    "وضعیت چیست",
    "چی اجراست",
    "چی در حال اجراست",
    "چی داره اجرا میشه",
    "چه چیزی در حال اجراست",
    "چه چیزی در حال اجرا است",
    "چه چیزهایی در حال اجراست",
    "چه چیزهایی در حال اجرا است",
    "الان چی در حال اجراست",
    "الان چی داره اجرا میشه",
    "چه کارهایی در حال انجام است",
    "چه کاری در حال انجام است",
];

const WAITS: &[&str] = &[
    "what waits",
    "what is waiting",
    "whats waiting",
    "what waits for me",
    "what is waiting for me",
    "whats waiting for me",
    "what needs me",
    "any questions",
    "چی منتظره",
    "چی منتظر منه",
    "چی منتظر من است",
    "چه چیزی منتظر است",
    "چه چیزی منتظر من است",
    "چه چیزهایی منتظر من است",
    "چه چیزهایی منتظر است",
];

const REMINDERS: &[&str] = &[
    "reminders",
    "my reminders",
    "show reminders",
    "show my reminders",
    "what are my reminders",
    "یادآوری ها",
    "یادآوری های من",
    "یادآورها",
    "یادآورهای من",
];

/// The words that stop, alone or with what is named beside them.
const STOP: &[&str] = &["stop", "stop it", "stop that", "stop the work", "بس کن", "متوقف کن", "متوقفش کن", "نگه دار"];

const REMIND: &[&str] = &["remind me", "set a reminder", "reminder"];
/// After "remind me": the words that ask to be told something now, not later.
const TELL: &[&str] =
    &["what", "whats", "how", "why", "who", "whom", "where", "which", "whether", "if", "when", "again", "of"];
const REMIND_FA: &[&str] =
    &["به من یادآوری کن", "یادآوری کن", "یادم بنداز", "یادم بینداز", "یادم بیانداز", "یادم بیار", "یادم بیاور"];

/// A line in one spelling: small letters, the Persian ی and ک whichever keyboard wrote them, digits as 0 to 9, no
/// marks of direction, one space between words, and a space where a zero-width one stood.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            'ي' | 'ى' => out.push('ی'),
            'ك' => out.push('ک'),
            '\u{6f0}'..='\u{6f9}' => out.push(char::from(b'0' + (c as u32 - 0x6f0) as u8)),
            '\u{660}'..='\u{669}' => out.push(char::from(b'0' + (c as u32 - 0x660) as u8)),
            '\u{200c}' => out.push(' '),
            '\u{200d}' | '\u{200e}' | '\u{200f}' | '\u{61c}' | '\u{2066}'..='\u{2069}' | '\u{202a}'..='\u{202e}' => {}
            '\u{64b}'..='\u{652}' | '\u{640}' => {}
            '’' | '\'' => {}
            c => out.extend(c.to_lowercase()),
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out.trim_end_matches(['.', '!', '?', '؟', '،', ',', ' ']).to_string()
}

/// The same with no spaces: where a word is cut in Persian is the writer's own ("می شود", "میشود").
fn close(text: &str) -> String {
    plain(text).chars().filter(|c| !c.is_whitespace()).collect()
}

fn is(line: &str, all: &[&str]) -> bool {
    let line = close(line);
    all.iter().any(|w| close(w) == line)
}

/// What the line asks of the program; none: it is a question for the model.
pub fn wish(text: &str) -> Option<Wish> {
    if text.lines().filter(|l| !l.trim().is_empty()).count() != 1 {
        return None;
    }
    if is(text, RUNS) {
        return Some(Wish::Runs);
    }
    if is(text, WAITS) {
        return Some(Wish::Waits);
    }
    if is(text, REMINDERS) {
        return Some(Wish::Reminders);
    }
    if is(text, STOP) {
        return Some(Wish::Stop(String::new()));
    }
    let line = plain(text);
    let asks = text.trim_end().ends_with(['?', '؟']);
    let after =
        REMIND.iter().find_map(|w| line.strip_prefix(w).filter(|rest| rest.is_empty() || rest.starts_with(' ')));
    if after.is_some() || REMIND_FA.iter().any(|w| line.contains(&plain(w))) {
        // "remind me how a rebase works" asks to be told something now, and "reminder apps" are a subject: both are the
        // model's, unless a time stands in the line all the same.
        let first = after.and_then(|rest| rest.split(' ').find(|w| !w.is_empty()));
        let told = first.is_some_and(|w| TELL.contains(&w)) || (line.starts_with("reminder ") && first.is_some());
        if (asks || told) && reminder(text, chrono::Local::now().naive_local()).is_err() {
            return None;
        }
        return Some(Wish::Remind(text.trim().to_string()));
    }
    // A question about stopping something is one for the model.
    if asks {
        return None;
    }
    let named = line
        .strip_prefix("stop the ")
        .or_else(|| line.strip_prefix("stop "))
        .or_else(|| line.strip_prefix("توقف "))
        .or_else(|| line.strip_prefix("متوقف کن "))
        .or_else(|| line.strip_suffix(" را متوقف کن"))
        .or_else(|| line.strip_suffix(" رو متوقف کن"))
        .or_else(|| line.strip_suffix(" متوقف کن"))?;
    (named.split(' ').count() <= 6).then(|| Wish::Stop(named.trim_matches(['"', '«', '»', '“', '”']).to_string()))
}

/// Whether a thing at work, by its title, is the one named.
pub fn names(named: &str, title: &str) -> bool {
    let (named, title) = (plain(named), plain(title));
    !named.is_empty() && title.contains(&named)
}

/// A reminder as it was understood: its words, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    pub at: NaiveDateTime,
}

/// What is said when a reminder is not understood.
pub const HOW: &str = "Say when and what: \"remind me in 20 minutes to look at the build\", \"remind me at 15:30 to call \
Sara\", \"remind me tomorrow at 9 to send the report\".";

/// The words of a "remind me" read at `now`; why not, in words for the person. A date is not read: the time is at most
/// some days away, and the person sees it before it is kept.
pub fn reminder(text: &str, now: NaiveDateTime) -> Result<Said, String> {
    let how = || Err(HOW.to_string());
    // The words as typed, each beside its plain form: what is kept is what was typed.
    let mut words: Vec<(String, String)> =
        text.split_whitespace().map(|w| (w.to_string(), plain(w))).filter(|(_, p)| !p.is_empty()).collect();
    if !take(&mut words, REMIND, true) && !take(&mut words, REMIND_FA, false) {
        return how();
    }
    trim(&mut words);
    // The time stands first or last; the longest that reads as one is taken.
    let n = words.len();
    let plains: Vec<&str> = words.iter().map(|(_, p)| p.as_str()).collect();
    let found = (1..=n.min(7)).rev().find_map(|k| {
        when(&plains[..k], now).map(|at| (0..k, at)).or_else(|| when(&plains[n - k..], now).map(|at| (n - k..n, at)))
    });
    let Some((range, at)) = found else { return how() };
    words.drain(range);
    trim(&mut words);
    let text = words.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return how();
    }
    Ok(Said { text, at })
}

/// The first of `all` found in the words is taken out of them; `first`: only where it begins them.
fn take(words: &mut Vec<(String, String)>, all: &[&str], first: bool) -> bool {
    for w in all {
        let w = plain(w);
        let w: Vec<&str> = w.split(' ').collect();
        let last = if first { 0 } else { words.len().saturating_sub(w.len()) };
        for i in 0..=last {
            if words.len() >= i + w.len() && w.iter().zip(&words[i..]).all(|(w, (_, p))| w == p) {
                words.drain(i..i + w.len());
                return true;
            }
        }
    }
    false
}

/// The little words between the time and what is to be said are neither's.
fn trim(words: &mut Vec<(String, String)>) {
    const JOIN: &[&str] = &["to", "that", "about", "and", "که", "و", "تا", ":", "-", ","];
    while words.first().is_some_and(|(_, p)| JOIN.contains(&p.as_str())) {
        words.remove(0);
    }
    while words.last().is_some_and(|(_, p)| matches!(p.as_str(), "که" | "و" | "and" | ":" | "-")) {
        words.pop();
    }
}

fn number(w: &str) -> Option<i64> {
    match w {
        "a" | "an" | "one" | "یک" | "یه" => Some(1),
        "two" | "دو" => Some(2),
        "three" | "سه" => Some(3),
        "four" | "چهار" => Some(4),
        "five" | "پنج" => Some(5),
        "ten" | "ده" => Some(10),
        "fifteen" | "پانزده" => Some(15),
        "twenty" | "بیست" => Some(20),
        "thirty" | "سی" => Some(30),
        w => w.parse().ok().filter(|n| (1..=10_000).contains(n)),
    }
}

fn unit(w: &str) -> Option<Duration> {
    match w {
        "minute" | "minutes" | "min" | "mins" | "دقیقه" => Some(Duration::minutes(1)),
        "hour" | "hours" | "ساعت" => Some(Duration::hours(1)),
        "day" | "days" | "روز" => Some(Duration::days(1)),
        _ => None,
    }
}

/// The moment these words name, all of them; none when they name none.
fn when(w: &[&str], now: NaiveDateTime) -> Option<NaiveDateTime> {
    let later = |w: &str| matches!(w, "دیگر" | "دیگه" | "بعد");
    let half = Duration::minutes(30);
    let away = match w {
        ["in", "half", "an", "hour"] => Some(half),
        ["in", n, u] => unit(u).zip(number(n)).map(|(u, n)| u * n as i32),
        ["نیم", "ساعت", l] if later(l) => Some(half),
        [n, u, l] if later(l) => unit(u).zip(number(n)).map(|(u, n)| u * n as i32),
        [n, "ساعت", "و", "نیم", l] if later(l) => number(n).map(|n| Duration::hours(1) * n as i32 + half),
        _ => None,
    };
    if let Some(away) = away {
        // A minute is the finest that is kept.
        return now.checked_add_signed(away).filter(|_| away <= Duration::days(366));
    }
    let today = now.date();
    let tomorrow = today.checked_add_signed(Duration::days(1))?;
    let (day, rest): (Option<NaiveDate>, &[&str]) = match w {
        ["tomorrow" | "فردا", rest @ ..] | [rest @ .., "tomorrow" | "فردا"] => (Some(tomorrow), rest),
        ["today" | "tonight" | "امروز" | "امشب", rest @ ..] | [rest @ .., "today" | "tonight" | "امروز" | "امشب"] => {
            (Some(today), rest)
        }
        rest => (None, rest),
    };
    let night = w.iter().any(|w| matches!(*w, "tonight" | "امشب"));
    let (rest, said) = match rest {
        ["at" | "ساعت" | "در", "ساعت", rest @ ..] | ["at" | "ساعت", rest @ ..] => (rest, true),
        rest => (rest, false),
    };
    // A number alone is a number: a time is said with "at" or a day, or is written as one (15:30, 3pm).
    let (time, open) = clock(rest)?;
    if !said && day.is_none() && rest.len() == 1 && rest[0].parse::<u32>().is_ok() {
        return None;
    }
    let time =
        if night && open && time.hour() < 12 { time.overflowing_add_signed(Duration::hours(12)).0 } else { time };
    match day {
        Some(d) => Some(d.and_time(time)).filter(|at| *at > now),
        // The next time the clock shows it: "at 3" is 3 or 15 o'clock, whichever comes first.
        None => {
            let twelve = time.overflowing_add_signed(Duration::hours(12)).0;
            let mut all = vec![today.and_time(time), tomorrow.and_time(time)];
            if open {
                all.extend([today.and_time(twelve), tomorrow.and_time(twelve)]);
            }
            all.into_iter().filter(|at| *at > now).min()
        }
    }
}

/// A time of day, and whether it leaves open which half of the day is meant.
fn clock(w: &[&str]) -> Option<(NaiveTime, bool)> {
    let of = |hm: &str| -> Option<(u32, u32, bool)> {
        match hm.split_once(':') {
            Some((h, m)) if m.len() == 2 => Some((h.parse().ok()?, m.parse().ok()?, h.len() == 1)),
            Some(_) => None,
            None => Some((hm.parse().ok()?, 0, true)),
        }
    };
    let (hm, half): (&str, Option<bool>) = match w {
        ["noon" | "ظهر"] => return NaiveTime::from_hms_opt(12, 0, 0).map(|t| (t, false)),
        [hm, "am" | "صبح"] => (hm, Some(false)),
        [hm, "pm" | "عصر" | "شب" | "ظهر"] | [hm, "بعد", "از", "ظهر"] | [hm, "بعدازظهر"] => {
            (hm, Some(true))
        }
        [one] => match (one.strip_suffix("am"), one.strip_suffix("pm")) {
            (Some(hm), _) => (hm, Some(false)),
            (_, Some(hm)) => (hm, Some(true)),
            _ => (one, None),
        },
        _ => return None,
    };
    let (h, m, short) = of(hm)?;
    let h = match half {
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(false) => h % 12,
        Some(true) => h % 12 + 12,
        None => h,
    };
    NaiveTime::from_hms_opt(h, m, 0).map(|t| (t, half.is_none() && short && (1..=11).contains(&h)))
}

/// A moment as the person reads it: "at 15:30", "tomorrow at 09:00", "on Friday 2 January at 09:00".
pub fn said(at: NaiveDateTime, now: NaiveDateTime) -> String {
    let time = at.format("%H:%M");
    match (at.date() - now.date()).num_days() {
        0 => format!("at {time}"),
        1 => format!("tomorrow at {time}"),
        _ if at.year() == now.year() => format!("on {} at {time}", at.format("%A %-d %B")),
        _ => format!("on {} at {time}", at.format("%-d %B %Y")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_line_that_asks_the_program_is_its_own_in_either_spelling_and_a_question_is_the_models() {
        for (line, wish_) in [
            ("What's running?", Wish::Runs),
            ("  what is running ", Wish::Runs),
            ("چی در حال اجراست؟", Wish::Runs),
            // The Arabic ي and ك, and a zero-width space in a word.
            ("چي داره اجرا مي\u{200c}شه؟", Wish::Runs),
            ("چی داره اجرا میشه", Wish::Runs),
            ("What is waiting for me?", Wish::Waits),
            ("چه چیزی منتظر من است؟", Wish::Waits),
            ("Stop.", Wish::Stop(String::new())),
            ("بس كن", Wish::Stop(String::new())),
            ("stop the Dev Server", Wish::Stop("dev server".into())),
            ("npm run dev را متوقف کن", Wish::Stop("npm run dev".into())),
            ("Reminders", Wish::Reminders),
            ("یادآوری\u{200c}ها", Wish::Reminders),
        ] {
            assert_eq!(wish(line), Some(wish_), "{line}");
        }
        for line in [
            "remind me how a rebase works",
            "Remind me what a mutex is",
            "remind me to stretch?",
            "reminder apps for linux",
            "چطور یادآوری کن را در گوشی خاموش کنم؟",
            "What is running in a mutex?",
            "What is a stop word?",
            "stop words in nlp?",
            "Why does the server stop",
            "stop\nand think",
            "stop using unwrap in every one of these files please",
            "چرا سرور متوقف شد؟",
            "",
        ] {
            assert_eq!(wish(line), None, "{line}");
        }
        // A time in the line, or nothing a model could be asked: it is a reminder, or is told how one is said.
        for line in ["remind me", "remind me to stretch", "reminder at 5 to call Sara", "remind me at 5 to call?"] {
            assert!(matches!(wish(line), Some(Wish::Remind(_))), "{line}");
        }
        assert!(names("dev", "npm run dev") && !names("", "x") && !names("prod", "npm run dev"));
    }

    fn at(d: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, d).and_then(|d| d.and_hms_opt(h, m, 0)).expect("a time")
    }

    #[test]
    fn a_reminder_is_read_in_the_ways_people_say_it() {
        let now = at(25, 14, 3);
        for (line, text, when) in [
            ("Remind me in 20 minutes to look at the build", "look at the build", at(25, 14, 23)),
            ("remind me to look at the Build in 20 minutes", "look at the Build", at(25, 14, 23)),
            ("remind me in an hour to eat", "eat", at(25, 15, 3)),
            ("remind me in half an hour that tea is ready", "tea is ready", at(25, 14, 33)),
            ("remind me at 15:30 to call Sara", "call Sara", at(25, 15, 30)),
            ("remind me to call Sara at 3", "call Sara", at(25, 15, 0)),
            ("remind me at 1 to eat", "eat", at(26, 1, 0)),
            ("remind me at 09:00 to eat", "eat", at(26, 9, 0)),
            ("remind me to eat at 9 pm", "eat", at(25, 21, 0)),
            ("remind me tomorrow at 9 to send 3 reports", "send 3 reports", at(26, 9, 0)),
            ("remind me to send it tomorrow at 9am", "send it", at(26, 9, 0)),
            ("remind me tonight at 8 to rest", "rest", at(25, 20, 0)),
            ("۲۰ دقیقه دیگه یادم بنداز بیلد رو ببینم", "بیلد رو ببینم", at(25, 14, 23)),
            ("یادم بنداز نیم ساعت دیگر چای بخورم", "چای بخورم", at(25, 14, 33)),
            ("ساعت ۱۵:۳۰ یادم بنداز که به سارا زنگ بزنم", "به سارا زنگ بزنم", at(25, 15, 30)),
            ("فردا ساعت ۹ صبح به من یادآوری کن گزارش را بفرستم", "گزارش را بفرستم", at(26, 9, 0)),
        ] {
            assert!(matches!(wish(line), Some(Wish::Remind(_))), "{line}");
            assert_eq!(reminder(line, now), Ok(Said { text: text.into(), at: when }), "{line}");
        }
    }

    #[test]
    fn one_with_no_time_no_words_or_a_time_gone_is_said_not_guessed() {
        let now = at(25, 14, 3);
        for line in [
            "remind me",
            "remind me to eat",
            "remind me in 20 minutes",
            "remind me to buy 3",
            "remind me today at 09:00 to eat",
            "remind me at 25:00 to eat",
            "remind me tomorrow to eat",
            "یادم بنداز",
        ] {
            assert_eq!(reminder(line, now), Err(HOW.to_string()), "{line}");
        }
    }

    #[test]
    fn a_moment_is_said_as_far_as_it_is_away() {
        let now = at(25, 14, 3);
        assert_eq!(said(at(25, 15, 30), now), "at 15:30");
        assert_eq!(said(at(26, 9, 0), now), "tomorrow at 09:00");
        assert_eq!(said(at(28, 9, 0), now), "on Monday 28 December at 09:00");
        let far = NaiveDate::from_ymd_opt(2027, 1, 2).and_then(|d| d.and_hms_opt(9, 0, 0)).expect("a time");
        assert_eq!(said(far, now), "on 2 January 2027 at 09:00");
    }
}
