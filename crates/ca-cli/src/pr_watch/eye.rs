//! When the forge is asked again, and what comes of an answer. No clock and no program is in here: each look is given
//! the time since the watch of this commit began.
//!
//! The first look after a push is half a minute later, and the looks slow down to one in five minutes while nothing
//! changes. What passes (no network, a forge that is broken) is waited for; what would be the same the next time ends
//! the watch. Nothing is waited for without an end.

use std::time::Duration;

use crate::forge::checks::{Check, Seen, Standing, State, Trouble};
use crate::pull_request::push::Target;

/// How long everything takes.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub first: Duration,
    /// Between two looks at most, while the forge answers.
    pub most: Duration,
    /// Between two looks at most, while it does not.
    pub slow: Duration,
    /// How long a commit may have no check at all.
    pub none: Duration,
    /// How long the forge may be away.
    pub away: Duration,
    /// How long the checks of one commit are watched.
    pub whole: Duration,
}

const MINUTE: Duration = Duration::from_secs(60);

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            first: Duration::from_secs(30),
            most: MINUTE * 5,
            slow: MINUTE * 10,
            none: MINUTE * 10,
            away: MINUTE * 60 * 6,
            whole: MINUTE * 60 * 24,
        }
    }
}

/// How many checks there are, and how many of them have passed and failed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub all: usize,
    pub passed: usize,
    pub failed: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Look again after so long; with what is to be said, if anything.
    Again(Duration, Option<String>),
    /// All have passed, or there is nothing more to wait for: the last words.
    Over(String),
    Failed,
}

/// The watch of one commit's checks.
pub struct Eye {
    pace: Pace,
    wait: Duration,
    /// The commit that was replaced by a push: the forge may name it for a while yet.
    old: Option<String>,
    head: String,
    counts: Counts,
    /// Since when it has had no check, or the forge has been away.
    none: Duration,
    away: Option<Duration>,
    /// All was done at the last look: a check may still join, so it is looked at once more.
    done: bool,
    /// Something had failed at the last look, while others ran.
    failing: bool,
}

fn minutes(d: Duration) -> String {
    match d.as_secs().div_ceil(60) {
        0 | 1 => "a minute".into(),
        n if n < 120 => format!("{n} minutes"),
        n => format!("{} hours", n.div_ceil(60)),
    }
}

/// How long a forge that asks to be left alone is: as long as it says and a little more, never not at all, and not
/// longer than one that does not answer is waited for, whatever it says.
pub fn pause(pace: &Pace, asks: Option<Duration>) -> Duration {
    asks.map_or(pace.first * 4, |w| w.saturating_add(pace.first / 6)).clamp(pace.first, pace.away.max(pace.first))
}

fn names(checks: &[Check], state: State) -> String {
    let all: Vec<&str> = checks.iter().filter(|c| c.state == state).map(|c| c.name.as_str()).collect();
    listed(&all)
}

/// The first few of them, and how many more there are.
pub fn listed(all: &[&str]) -> String {
    let more = all.len().saturating_sub(5);
    let mut out = all.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    if more > 0 {
        out.push_str(&format!(" and {more} more"));
    }
    out
}

impl Eye {
    pub fn new(pace: Pace, old: Option<String>) -> Eye {
        Eye {
            pace,
            wait: pace.first,
            old,
            head: String::new(),
            counts: Counts::default(),
            none: Duration::ZERO,
            away: None,
            done: false,
            failing: false,
        }
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// The forge did not answer, or not with what was asked.
    fn trouble(&mut self, now: Duration, t: &Trouble) -> Next {
        let (said, wait) = match t {
            Trouble::Stopped => return Next::Over("It was stopped.".into()),
            Trouble::Refused(said) => return Next::Over(said.clone()),
            Trouble::Missing => {
                return Next::Over("The forge does not have it any more, or your sign-in may not see it.".into());
            }
            Trouble::Busy(wait) => {
                ("it asks to be left alone for a while (its rate limit)".to_string(), pause(&self.pace, *wait))
            }
            Trouble::Away(said) => (said.clone(), Duration::ZERO),
        };
        let first = self.away.is_none();
        let since = *self.away.get_or_insert(now);
        if now.saturating_sub(since) >= self.pace.away {
            return Next::Over(format!("The forge has not answered for {}: {said}.", minutes(self.pace.away)));
        }
        self.wait = if first { self.pace.first } else { self.wait * 2 }.min(self.pace.slow);
        let wait = self.wait.max(wait);
        let said = first.then(|| {
            format!(
                "The checks could not be asked about: {said}. The watch goes on, and looks again in {}.",
                minutes(wait)
            )
        });
        Next::Again(wait, said)
    }

    /// What comes of a look, made `now` after the watch of this commit began.
    pub fn look(&mut self, now: Duration, seen: &Result<Seen, Trouble>, target: &Target) -> Next {
        let seen = match seen {
            Ok(seen) => seen,
            Err(t) => return self.trouble(now, t),
        };
        let back = self.away.take().map(|_| "The forge answers again.".to_string());
        if back.is_some() {
            self.wait = self.pace.first;
            // While it was away nobody could see a check begin.
            self.none = now;
        }
        if let Some(over) = target.over(seen.standing) {
            return Next::Over(over);
        }
        debug_assert_eq!(seen.standing, Standing::Open);
        // After a push the forge names the commit before it for a moment: its checks say nothing of the new one.
        let checks: &[Check] = if self.old.as_deref() == Some(&seen.head) { &[] } else { &seen.checks };
        if self.head != seen.head {
            self.head.clone_from(&seen.head);
            (self.none, self.done, self.failing) = (now, false, false);
        }
        let of = |state: State| checks.iter().filter(|c| c.state == state).count();
        let counts = Counts { all: checks.len(), passed: of(State::Passed), failed: of(State::Failed) };
        let changed = counts != self.counts;
        self.counts = counts;
        let waiting = of(State::Waiting);
        if counts.all > 0 {
            self.none = now;
        } else if now.saturating_sub(self.none) >= self.pace.none {
            return Next::Over(format!(
                "No check has begun for it in {}: there may be none, or they wait for somebody's approval there.",
                minutes(self.pace.none)
            ));
        }
        // The others may fail of something else, so they are waited for, but not for long.
        if counts.failed > 0 {
            if waiting == 0 || self.failing {
                return Next::Failed;
            }
            self.failing = true;
            self.wait = self.pace.first;
            return Next::Again(self.wait, back);
        }
        self.failing = false;
        if counts.all > 0 && waiting == 0 {
            if self.done && !changed {
                let person = names(checks, State::Person);
                return Next::Over(if person.is_empty() {
                    format!("All checks of {} have passed ({}): {}", target.name(), counts.all, target.url)
                } else {
                    format!(
                        "{person} waits for somebody on the forge, or was cancelled there. Nothing else has failed: {}",
                        target.url
                    )
                });
            }
            self.done = true;
            self.wait = self.pace.first;
            return Next::Again(self.wait, back);
        }
        self.done = false;
        if now >= self.pace.whole {
            return Next::Over(format!("Its checks have not ended in {}.", minutes(self.pace.whole)));
        }
        self.wait = if changed { self.pace.first } else { (self.wait * 5 / 4).min(self.pace.most) };
        Next::Again(self.wait, back)
    }
}

#[cfg(test)]
mod tests;
