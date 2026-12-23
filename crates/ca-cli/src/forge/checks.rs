//! How the checks of a request stand: a commit's check runs and statuses on GitHub, the jobs of a request's pipeline on
//! GitLab, and the log of one that failed. Everything here only asks.
//!
//! A check is what a program or a person outside named and wrote: its name is one short line here, and its log is
//! data, never words of the forge's or the person's.
//!
//! [`Trouble`] tells an outage, which passes, from what will be the same the next time.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::run::{self, Halt, Keep};
use super::{Client, Forge, Refused, Repo, WAIT, is_commit, quiet, visible};

/// The most pages of a hundred checks that are read: more than a commit has, as one that is left out could have failed.
const PAGES: u64 = 30;

/// The most that is read of an answer: a hundred checks may each hold pages of their own words.
const ANSWER: usize = 16 << 20;

/// The most kept of a log, from its end.
const LOG: usize = 4 << 20;

/// The most characters of what a check without a log says of itself.
const WORDS: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Passed,
    Failed,
    /// Nothing the code does changes it: it was cancelled, or it waits for a person's approval or press.
    Person,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: State,
    /// What it says of itself.
    pub said: String,
    /// The address of its log (none: it has none that can be read there).
    log: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Open,
    Merged,
    Closed,
}

/// A request and its checks at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub standing: Standing,
    /// The commit the request is at there.
    pub head: String,
    pub checks: Vec<Check>,
    /// GitLab's number of the pipeline they are of (0: none, or another forge).
    pub run: u64,
}

/// Why the forge gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Stopped,
    /// It asks to be left alone, for so long when it says so.
    Busy(Option<Duration>),
    /// It is not there, for now or for good.
    Missing,
    /// It could not be reached, or it is broken: another time it may answer.
    Away(String),
    /// It would say the same the next time (no sign-in, no right to it).
    Refused(String),
}

impl Client {
    fn asked(&self, at: &str, keep: Keep) -> Result<String, Trouble> {
        let mut cmd = std::process::Command::new(&self.program);
        cmd.args(["api", "--hostname", &self.host, "--method", "GET", at]).current_dir(&self.folder);
        quiet(&mut cmd);
        run::own_group(&mut cmd);
        let name = self.forge.program();
        let ran = run::limited_kept(cmd, None, WAIT, &self.stop, true, keep).map_err(|h| match h {
            Halt::Stopped => Trouble::Stopped,
            h => Trouble::Away(format!("{name}: {h}")),
        })?;
        if ran.ok {
            return Ok(ran.out);
        }
        let all = format!("{}\n{}", ran.err, ran.out).to_lowercase();
        if ["rate limit", "http 429", "too many requests", "retry later"].iter().any(|w| all.contains(w)) {
            return Err(Trouble::Busy(None));
        }
        Err(match self.refused(ran.code, &ran.out, &ran.err) {
            Refused::Stopped => Trouble::Stopped,
            Refused::NotFound => Trouble::Missing,
            Refused::NotSignedIn(said) => Trouble::Refused(said),
            Refused::Said(said) if ["http 403", "403 forbidden"].iter().any(|w| all.contains(w)) => {
                Trouble::Refused(said)
            }
            Refused::Said(said) => Trouble::Away(said),
        })
    }

    fn read(&self, at: &str) -> Result<Value, Trouble> {
        let said = match self.asked(at, Keep::First(ANSWER)) {
            Err(Trouble::Busy(None)) => return Err(Trouble::Busy(self.free_again())),
            said => said?,
        };
        serde_json::from_str(said.trim())
            .map_err(|_| Trouble::Away(format!("{} answered with something that is not JSON", self.forge.program())))
    }

    /// When GitHub answers again, by its own word (asking for that is not counted there). None: it does not say.
    fn free_again(&self) -> Option<Duration> {
        if self.forge != Forge::GitHub {
            return None;
        }
        let said = self.asked("rate_limit", Keep::First(ANSWER)).ok()?;
        let core = serde_json::from_str::<Value>(said.trim()).ok()?.pointer("/resources/core")?.clone();
        if core["remaining"].as_u64()? > 0 {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some(Duration::from_secs(core["reset"].as_u64()?).saturating_sub(now))
    }

    /// Every page of a list: `list` finds it in an answer.
    fn pages(&self, at: &str, list: impl Fn(&Value) -> Option<Vec<Value>>) -> Result<Vec<Value>, Trouble> {
        let mut all = Vec::new();
        for page in 1..=PAGES {
            let v = self.read(&format!("{at}?per_page=100&page={page}"))?;
            let part = list(&v).ok_or_else(|| Trouble::Away("the forge's answer has no list in it".into()))?;
            let last = part.len() < 100;
            all.extend(part);
            if last {
                break;
            }
        }
        Ok(all)
    }

    fn request_at(&self, base: &Repo, number: u64) -> Result<(Standing, String, Value), Trouble> {
        let odd = || Trouble::Away("the forge's answer has no request in it".into());
        let (at, head) = match self.forge {
            Forge::GitHub => (format!("{}/pulls/{number}", base.at), "/head/sha"),
            Forge::GitLab => (format!("{}/merge_requests/{number}", base.at), "/sha"),
        };
        let v = self.read(&at)?;
        let standing = match v["state"].as_str().ok_or_else(odd)? {
            "merged" => Standing::Merged,
            "closed" if v["merged"] == true => Standing::Merged,
            "closed" => Standing::Closed,
            _ => Standing::Open,
        };
        let head = v.pointer(head).and_then(Value::as_str).filter(|h| is_commit(h)).ok_or_else(odd)?.to_string();
        Ok((standing, head, v))
    }

    /// Whether a request is still open there.
    pub fn standing(&self, base: &Repo, number: u64) -> Result<Standing, Trouble> {
        self.request_at(base, number).map(|(standing, ..)| standing)
    }

    /// A request and its checks as they are now. `after`: a pipeline of GitLab's up to this number is one from before
    /// the last push, which the request names until its next one is made.
    pub fn look(&self, base: &Repo, number: u64, after: u64) -> Result<Seen, Trouble> {
        let (standing, head, request) = self.request_at(base, number)?;
        let (mut checks, mut run) = (Vec::new(), 0);
        if standing == Standing::Open {
            // A commit that was just pushed may not be known yet to all of the forge.
            let soon = |t| match t {
                Trouble::Missing => Trouble::Away("the forge does not know the commit's checks yet".into()),
                t => t,
            };
            (checks, run) = match self.forge {
                Forge::GitHub => (self.github(base, &head).map_err(soon)?, 0),
                Forge::GitLab => self.gitlab(&request, &head, after).map_err(soon)?,
            };
        }
        Ok(Seen { standing, head, checks, run })
    }

    fn github(&self, base: &Repo, head: &str) -> Result<Vec<Check>, Trouble> {
        let at = format!("{}/commits/{head}", base.at);
        let runs = self.pages(&format!("{at}/check-runs"), |v| v["check_runs"].as_array().cloned())?;
        let statuses = self.pages(&format!("{at}/status"), |v| v["statuses"].as_array().cloned())?;
        let run = |r: &Value| Check {
            name: name(&r["name"]),
            state: match (r["status"].as_str(), r["conclusion"].as_str()) {
                (Some("completed"), Some("success" | "neutral" | "skipped")) => State::Passed,
                (Some("completed"), Some("cancelled" | "action_required" | "stale")) => State::Person,
                (Some("completed"), _) => State::Failed,
                _ => State::Waiting,
            },
            said: words(&[&r["output"]["title"], &r["output"]["summary"], &r["output"]["text"]]),
            // A job of GitHub's own has the number of its check.
            log: r["id"]
                .as_u64()
                .filter(|_| r["app"]["slug"] == "github-actions")
                .map(|id| format!("{}/actions/jobs/{id}/logs", base.at)),
        };
        let status = |s: &Value| Check {
            name: name(&s["context"]),
            state: match s["state"].as_str() {
                Some("success") => State::Passed,
                Some("failure" | "error") => State::Failed,
                _ => State::Waiting,
            },
            said: words(&[&s["description"], &s["target_url"]]),
            log: None,
        };
        Ok(runs.iter().map(run).chain(statuses.iter().map(status)).collect())
    }

    fn gitlab(&self, request: &Value, head: &str, after: u64) -> Result<(Vec<Check>, u64), Trouble> {
        let line = &request["head_pipeline"];
        let (Some(id), Some(project)) = (line["id"].as_u64(), line["project_id"].as_u64()) else {
            return Ok((vec![], 0));
        };
        // One of the merged result is at a commit of the forge's own, which is not the branch's.
        let of_request = line["ref"].as_str().is_some_and(|r| r.starts_with("refs/merge-requests/"));
        if id <= after || (line["sha"] != head && !of_request) {
            return Ok((vec![], 0));
        }
        let jobs = self.pages(&format!("projects/{project}/pipelines/{id}/jobs"), |v| v.as_array().cloned())?;
        let whole = line["status"].as_str().unwrap_or("");
        let mut checks: Vec<Check> = jobs
            .iter()
            // Those after a step that waits for a person are never begun before it is pressed.
            .filter(|j| !(whole == "manual" && j["status"] == "created"))
            .map(|j| {
                let optional = j["allow_failure"] == true;
                Check {
                    name: name(&j["name"]),
                    state: match j["status"].as_str() {
                        Some("success" | "skipped") => State::Passed,
                        Some("failed" | "manual" | "canceled") if optional => State::Passed,
                        Some("failed") => State::Failed,
                        Some("canceled" | "manual") => State::Person,
                        _ => State::Waiting,
                    },
                    said: words(&[&j["failure_reason"]]),
                    log: j["id"].as_u64().map(|job| format!("projects/{project}/jobs/{job}/trace")),
                }
            })
            .collect();
        // What the jobs do not explain (a pipeline that one of them started, a status from outside) is the
        // pipeline's own word.
        let state = match whole {
            "success" | "skipped" => State::Passed,
            "failed" => State::Failed,
            "canceled" | "manual" => State::Person,
            _ => State::Waiting,
        };
        if state != State::Passed && !checks.iter().any(|c| c.state == state) {
            checks.push(Check { name: "pipeline".into(), state, said: words(&[&line["web_url"]]), log: None });
        }
        Ok((checks, id))
    }

    /// The end of a check's log (none: it has none, or it is gone).
    pub fn log(&self, check: &Check) -> Result<Option<String>, Trouble> {
        let Some(at) = &check.log else { return Ok(None) };
        match self.asked(at, Keep::Last(LOG)) {
            Ok(log) => Ok(Some(log).filter(|l| !l.trim().is_empty())),
            Err(Trouble::Missing) => Ok(None),
            Err(Trouble::Busy(None)) => Err(Trouble::Busy(self.free_again())),
            Err(t) => Err(t),
        }
    }
}

#[cfg(test)]
impl Check {
    pub fn sample(name: &str, state: State) -> Check {
        Check { name: name.into(), state, said: String::new(), log: None }
    }
}

/// A check's name as one short line.
fn name(v: &Value) -> String {
    let all = visible(v.as_str().unwrap_or(""));
    let line = all.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() { "a check without a name".into() } else { line.chars().take(80).collect() }
}

fn words(all: &[&Value]) -> String {
    let said: Vec<&str> = all.iter().filter_map(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).collect();
    said.join("\n").chars().take(WORDS).collect()
}

#[cfg(test)]
mod tests;
