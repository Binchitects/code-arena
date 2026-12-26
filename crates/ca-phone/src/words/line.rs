//! What is said of the computer, of pairing and of a yes.

use chrono::{Local, TimeZone as _};

use crate::No;
use crate::line::LineError;

/// Refusals that no waiting changes: the computer is not dialled again until the person does something.
pub const STAYS: &[&str] = &["not_paired", "bad_proof", "denied", "app_old", "program_old"];

pub const NOT_OURS: &str =
    "This is not a code of Code Arena. On the computer, open Settings, Phones, and read the code there.";
pub const NEWER_CODE: &str = "This code was made by a newer Code Arena. Get the newer version of this app first.";
pub const BROKEN_CODE: &str = "This is not the whole code. Read it again, or paste all of its text.";
pub const NO_KEYS: &str = "This phone's keys are not made yet. Try again.";
pub const NO_LOCK: &str = "This phone has no screen lock. Set one in Android's settings first: it guards every yes.";
pub const NOT_THAT_ONE: &str = "This phone is not paired with that computer any more.";
pub const PAIR_WHAT: &str =
    "This phone will then see that computer's chats and work, and do there what you allow on the computer.";
pub const PAIR_HOW: &str = "The next screen shows six digits: compare them with the computer's.";

// ---- a question's sheet ----

pub const ASKS_WHAT: &str = "The computer asks something this app cannot read";
pub const AS_IT_CAME: &str = "As it came";
pub const NOT_READ: &str =
    "This app cannot read this question, so it cannot be allowed here. Allow it on the computer, or deny it.";
pub const CUT: &str = "This question is too long for a phone and is not here whole. It can be denied here and allowed on \
     the computer alone.";
pub const NOT_WHOLE: &str = "This question cannot be shown whole here, so it cannot be allowed here. Allow it on the \
     computer, or deny it.";
pub const HIDDEN: &str = "There are signs in this that nobody sees or that turn the order of what is read. They are \
     written out below the row that has them.";
pub const WRITTEN_OUT: &str = "The same, with its hidden signs written out";
pub const THIS_TOOL: &str = "this tool";
pub const ALSO: &str = "The computer also says";
pub const BY_A_JOB: &str = "Work in the background asks this.";
pub const BY_A_RUN: &str = "A schedule's run asks this.";
pub const TIMELESS: &str = "It runs with no time limit.";
pub const BACKGROUND: &str = "It runs in the background.";
pub const READ_FIRST: &str = "Read it first. Allow is here in a moment.";
pub const SIGNING: &str = "Confirm with your fingerprint or the screen lock. Nothing is sent before that.";
pub const TRY_AGAIN: &str = "Not sent. Try again.";
pub const NOT_CONFIRMED: &str = "Not confirmed, so nothing was sent.";
pub const YES_KEY_GONE: &str =
    "Not sent: this phone's key for a yes is gone, as its screen lock was changed. Pair the phone again.";
pub const NO_YES_KEY: &str = "This phone has no screen lock, so nothing can be allowed on it. It can be denied.";
pub const TAKEN: &str = "Taken. This one call runs, and nothing else was allowed.";
pub const NOT_ASKED: &str = "This is not asked any more: it was answered, or the work ended.";
pub const CHANGED: &str = "Something else is asked in its place by now. Close this and open the question again.";
pub const ANOTHER_OPEN: &str = "Something else is open already. Close that first.";
pub const LOCKED: &str = "The app is locked. Open it first.";

/// "SHOP-PC asks: run a command?"
pub fn asks_title(name: &str, title: &str) -> String {
    let mut letters = title.trim().chars();
    let begins = letters.next().unwrap_or_default();
    // A word of capitals stays one.
    let small = !letters.clone().next().is_some_and(char::is_uppercase);
    let begins = if small { begins.to_lowercase().to_string() } else { begins.to_string() };
    format!("{} asks: {begins}{}", first(name), letters.as_str())
}

pub fn asks_tool(name: &str, tool: &str) -> String {
    format!("{} asks: may {tool} run?", first(name))
}

pub fn more_lines(n: u64) -> String {
    format!("… {n} more changed line{}", if n == 1 { "" } else { "s" })
}

/// "High risk".
pub fn level(level: &str) -> String {
    let mut letters = level.chars();
    let begins = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{begins}{} risk", letters.as_str())
}

/// How likely a command does what cannot be taken back, by the reading the window shows.
pub fn risk(destructive: u32, outside: u32, network: u32) -> String {
    format!("How the computer reads it: destructive {destructive}%, outside the folder {outside}%, network {network}%.")
}

pub fn sent(name: &str) -> String {
    format!("Sent. {} has not taken it yet.", first(name))
}

pub fn sent_no(name: &str) -> String {
    format!("Your no was sent. {} has not taken it yet.", first(name))
}

pub fn away_now(name: &str) -> String {
    format!("{} is away: it cannot be answered now.", first(name))
}

pub fn asking_again(name: &str) -> String {
    format!("{name} is asked whether this still waits.")
}

pub fn no_answers(name: &str) -> String {
    format!("Code Arena on {name} cannot take an answer from a phone yet. Answer it there.")
}

pub fn no_right(name: &str) -> String {
    format!("{} does not allow this phone to answer. It can be changed there.", first(name))
}

/// Answered by somebody else, or by this phone on another line. `by`: the phone it was allowed on.
pub fn answered(answer: &str, by: Option<&str>, why: Option<&str>, name: &str) -> String {
    match (answer, by) {
        ("yes" | "always", Some(by)) => format!("It was allowed on {by} already."),
        ("yes" | "always", None) => format!("It was allowed on {name} already."),
        ("no", Some(by)) => format!("It was denied on {by} already."),
        ("no", None) => "It was denied already.".into(),
        _ => match why {
            Some(why) => format!("This is not asked any more: {why}."),
            None => NOT_ASKED.into(),
        },
    }
}

pub fn refused_answer(why: &LineError, name: &str) -> String {
    let said = match why {
        LineError::Refused(why, _) if why == "wrong" => {
            format!("{} could not check this phone's signature. Pair the phone again if it stays so.", first(name))
        }
        why => not_done(why, name),
    };
    format!("Not taken: {said}")
}

// ---- removed, watching, words on their way ----

/// The computer said that this phone is removed: what was kept of it is gone.
pub fn removed(name: &str) -> String {
    format!(
        "This phone was removed on {name}. Everything kept of it was taken off this phone. Chats in Arena are as they \
         were."
    )
}

/// The lasting notice. Android shows it to whoever holds the phone: nobody's words are in it.
pub const WATCHING: &str = "Code Arena watches a run";
pub const NOTHING_TO_WATCH: &str = "Nothing works there now, so there is nothing to watch.";

/// Words for a session of which the computer said nothing.
pub fn no_word(name: &str) -> String {
    format!("{} has not said that it has these words. Look at the chat before you send them again.", first(name))
}

/// A computer's name in a sentence.
pub fn named(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() { "the computer".into() } else { name.into() }
}

fn first(name: &str) -> String {
    if name == "the computer" { "The computer".into() } else { name.into() }
}

pub fn pair_title(name: &str) -> String {
    format!("Pair with {name}?")
}

pub fn dialling(name: &str) -> String {
    format!("Looking for {name}...")
}

pub fn compare(name: &str) -> String {
    format!("Does {name} show the same digits? Press Allow there, and only then.")
}

pub fn paired(name: &str) -> String {
    format!("Paired with {name}.")
}

pub fn addresses(name: &str) -> String {
    format!("The present addresses of {name} are kept.")
}

pub fn not_paired_yet(name: &str) -> String {
    format!("This phone is not paired with {name}. Ask there for a code that adds a phone.")
}

/// Why a pairing did not come about.
pub fn not_paired(why: &LineError, name: &str) -> String {
    let first = first(name);
    match why {
        LineError::Refused(why, text) => match (why.as_str(), text) {
            ("denied", _) => format!("{first} said no."),
            ("code_old", _) => "This code is used or too old. Make a new one on the computer.".into(),
            ("two_phones", _) => {
                "Another phone used the same code at the same time, so it was ended. Make a new one on the computer, \
                 and let nobody see it."
                    .into()
            }
            ("bad_proof", _) => format!("{first} could not check this phone's keys. Read the code again."),
            ("full", _) => format!("Too many phones ask {name} at once: too many for now. Try again in a minute."),
            ("off", _) => format!("Phones were switched off on {name}."),
            ("app_old", _) => format!("{first} needs a newer version of this app."),
            ("program_old", _) => format!("Code Arena on {name} is too old for this app. Update it there."),
            (_, Some(text)) => format!("{first} did not take this phone: {text}"),
            (_, None) => format!("{first} did not take this phone."),
        },
        LineError::OtherKey => format!(
            "The computer at that address is not {name}, or its key was changed. Nothing was sent to it. Make a new \
             code there and read that one."
        ),
        LineError::Keystore(_) => "This phone's keystore did not sign. Try again.".into(),
        _ => format!(
            "{first} could not be reached. Are both in the same network or VPN? The computer's firewall may keep the \
             port closed, too."
        ),
    }
}

/// The time of day by the phone's clock, with its day when that is not today.
fn at(since: i64, now: i64) -> String {
    let time = |ms: i64| Local.timestamp_millis_opt(ms).single();
    match (time(since), time(now)) {
        (Some(s), Some(n)) if s.date_naive() == n.date_naive() => s.format("%H:%M").to_string(),
        (Some(s), _) => s.format("%-d %b, %H:%M").to_string(),
        _ => String::new(),
    }
}

/// The line at the top while the computer does not answer.
pub fn away(name: &str, since: i64, now: i64, why: &LineError) -> String {
    let first = first(name);
    let since = at(since, now);
    match why {
        LineError::Refused(why, _) => match why.as_str() {
            "not_paired" | "bad_proof" => format!("{first} does not know this phone any more. Pair it again there."),
            "denied" => format!("{first} did not let this phone in again. Open the app once more to ask."),
            "app_old" => format!("{first} needs a newer version of this app."),
            "program_old" => format!("Code Arena on {name} is too old for this app. Update it there."),
            "off" => format!("Phones are switched off on {name} since {since}."),
            _ => format!("{first} is away since {since}."),
        },
        LineError::OtherKey => {
            format!("{first} is away since {since}: another computer answers at its address. Nothing was sent to it.")
        }
        LineError::Keystore(No::Gone) => format!("This phone's key is gone. Pair it with {name} again."),
        LineError::Keystore(_) => "This phone's keystore does not answer.".into(),
        _ => format!("{first} is away since {since}."),
    }
}

/// The line at the top while the person is asked on the computer.
pub fn asks(name: &str) -> String {
    format!("This phone was away for long. Press Allow on {name} to let it in again.")
}

/// Something that was not put on the line at all.
pub fn not_sent(why: &LineError, name: &str) -> String {
    let first = first(name);
    match why {
        LineError::NoComputer => "No computer is paired with this phone.".into(),
        LineError::Away => format!("{first} is away: this was not sent."),
        LineError::NotThere => format!("This is not on {name}."),
        LineError::NotYet => super::NOT_YET.into(),
        _ => not_done(why, name),
    }
}

/// Something that was said and did not come about, or nobody knows.
pub fn not_done(why: &LineError, name: &str) -> String {
    let first = first(name);
    match why {
        LineError::Broke => {
            format!("The line to {name} broke before it answered: it is not known whether this was done.")
        }
        LineError::Late => format!("{first} did not answer in time."),
        LineError::Refused(why, text) => match (why.as_str(), text) {
            ("rights", _) => format!("{first} does not allow this phone to do that. It can be changed there."),
            ("not_followed", _) => "This chat is not open on the phone any more. Open it again.".into(),
            ("gone", _) => format!("That is no more on {name}."),
            ("changed", _) => "Something else is asked by now.".into(),
            ("too_long", _) => format!("This is too long for the phone. Do it on {name}."),
            ("read_only", _) => format!("This chat can only be read here. Write on {name}."),
            ("words", _) => format!("Words that begin with / or ! are for the computer. Do that on {name}."),
            ("unknown" | "not_there_yet", _) => format!("Code Arena on {name} cannot do this yet."),
            (_, Some(text)) => text.clone(),
            (_, None) => format!("{first} could not do this."),
        },
        _ => not_sent_plain(&first),
    }
}

fn not_sent_plain(first: &str) -> String {
    format!("{first} is away: this was not done.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_of_another_day_says_its_day() {
        let noon = Local.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).single().map(|t| t.timestamp_millis()).unwrap_or(0);
        assert_eq!(at(noon, noon + 60_000), "12:00");
        assert_eq!(at(noon, noon + 24 * 3_600_000), "25 Dec, 12:00");
        assert_eq!(away("SHOP-PC", noon, noon, &LineError::Away), "SHOP-PC is away since 12:00.");
    }

    /// A phone has no terminal: no sentence sends the person to one.
    #[test]
    fn no_sentence_names_a_command() {
        let mut whys: Vec<LineError> =
            vec![LineError::NoComputer, LineError::Away, LineError::OtherKey, LineError::Broke, LineError::Late];
        whys.extend([LineError::NotThere, LineError::NotYet, No::Gone.into(), No::Late.into()]);
        let refusals = [
            "program_old",
            "app_old",
            "not_paired",
            "bad_proof",
            "code_old",
            "two_phones",
            "denied",
            "full",
            "off",
            "rights",
            "unknown",
            "wrong",
            "not_followed",
            "gone",
            "changed",
            "too_long",
            "read_only",
            "words",
            "not_there_yet",
            "failed",
        ];
        whys.extend(refusals.iter().map(|w| LineError::Refused((*w).into(), None)));
        for why in &whys {
            for said in [
                not_paired(why, "SHOP-PC"),
                away("SHOP-PC", 0, 0, why),
                not_sent(why, "SHOP-PC"),
                not_done(why, "SHOP-PC"),
            ] {
                assert!(!said.contains("code-arena") && !said.contains('`') && said.len() > 10, "{why:?}: {said}");
            }
        }
    }
}
