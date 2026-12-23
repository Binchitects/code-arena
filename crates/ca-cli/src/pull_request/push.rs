//! More commits for a request that is open already: what `/pr watch` pushes after the agent's fix. As for a new
//! request, the person is shown a [`Push`] and nothing leaves before their yes ([`Place::push`]): then exactly the
//! commit that was shown goes, to the branch and the remote that were shown, never by force.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::{Value, json};

use super::{Asked, Local, NEAR, No, Place, brief, changed, count, no, on_default};
use crate::forge::checks::{Standing, Trouble};
use crate::forge::{Client, Refused, Repo, visible};

/// The most commits and files the question names, each on a line.
const MOST_LINES: usize = 12;

/// The open request of the branch that is checked out.
#[derive(Clone)]
pub struct Target {
    pub client: Client,
    /// The repository it is merged into: its checks are asked of this one.
    pub base: Repo,
    pub remote: String,
    pub branch: String,
    pub number: u64,
    pub url: String,
}

impl Target {
    /// `pull request #7`, `merge request !7`.
    pub fn name(&self) -> String {
        named(&self.client, self.number)
    }

    /// As the forge has it now, in words, when it is open no more.
    pub fn over(&self, standing: Standing) -> Option<String> {
        let how = match standing {
            Standing::Open => return None,
            Standing::Merged => "was merged",
            Standing::Closed => "was closed",
        };
        Some(format!("The {} {how}: {}", self.name(), self.url))
    }
}

fn named(client: &Client, number: u64) -> String {
    let mark = if client.forge == crate::forge::Forge::GitHub { '#' } else { '!' };
    format!("{} {mark}{number}", client.forge.request())
}

/// The commits that would go to it.
#[derive(Clone)]
pub struct Push {
    local: Local,
    target: Target,
    /// The commit the branch is at there.
    from: String,
    subjects: Vec<String>,
    files: Vec<String>,
    /// More that is worth knowing.
    pub notes: Vec<String>,
    /// Stands for what the commits change: the same for the same changes.
    pub print: u64,
}

/// Why nothing was pushed.
#[derive(Debug, PartialEq, Eq)]
pub enum Unsent {
    /// It would be the same the next time.
    Over(String),
    /// The remote or the forge did not answer: the same question may be answered again.
    Again(String),
    Stopped,
}

impl Place {
    /// The open request of the branch that is checked out here.
    pub fn target(&self) -> Result<Target, No> {
        let l = self.local(&Asked::default())?;
        let client = self.client(&l)?;
        let refused = |e: Refused| match e {
            Refused::Stopped => No::Stopped,
            Refused::NotFound => No::Said(format!("{} on {}: {e}.", l.path, l.host)),
            e => No::Said(e.to_string()),
        };
        let head = client.repo(&l.path).map_err(refused)?;
        if l.branch == head.default_branch {
            return no(on_default(&l.branch, l.forge));
        }
        // A fork's branch may be asked to be merged into the repository it came from, or into the fork itself.
        for base in head.parent.as_deref().into_iter().chain([&head]) {
            if let Some(open) = client.open_request(base, &head, &l.branch).map_err(refused)? {
                let base = base.clone();
                return Ok(Target {
                    client,
                    base,
                    remote: l.remote,
                    branch: l.branch,
                    number: open.number,
                    url: open.url,
                });
            }
        }
        no(format!("No {} is open for {}: /pr opens one.", l.forge.request(), visible(&l.branch)))
    }

    /// Whether what is checked out here is the request's branch with all the forge has of it (`head`): else a fix
    /// made here could not be pushed.
    pub fn holds(&self, t: &Target, head: &str) -> Result<Local, No> {
        let l = self.local(&Asked { remote: Some(t.remote.clone()), ..Asked::default() })?;
        if l.branch != t.branch {
            return no(format!(
                "{} is checked out now, and the {} is of {}.",
                visible(&l.branch),
                t.name(),
                visible(&t.branch)
            ));
        }
        let how = self.how()?;
        if !self.has(&how, head)? || self.ask(&how, &["merge-base", "--is-ancestor", head, &l.head])?.is_none() {
            return no(format!(
                "{} has commits on {} that are not in yours. Nothing is ever sent by force: bring them in first (git pull).",
                visible(&l.branch),
                visible(&l.remote)
            ));
        }
        Ok(l)
    }

    /// What would be pushed over the commit the request is at (`from`). None: there is no newer one here. The remote
    /// is not asked: that is done after the yes.
    pub fn commits_for(&self, t: &Target, from: &str) -> Result<Option<Push>, No> {
        let local = self.holds(t, from)?;
        if local.head == from {
            return Ok(None);
        }
        let how = self.how()?;
        let range = format!("{from}..{}", local.head);
        let lines = |text: Option<String>| -> Vec<String> {
            visible(&text.unwrap_or_default()).lines().filter(|l| !l.is_empty()).map(str::to_string).collect()
        };
        let subjects = lines(self.ask(&how, &["log", "--reverse", "--format=%h %s", &range])?);
        let plain = ["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        let mut stat = plain.to_vec();
        stat.extend(["--stat=100", "--stat-count=10", &range]);
        let files = lines(self.ask(&how, &stat)?);
        let mut whole = plain.to_vec();
        whole.push(&range);
        let diff = self.run(&how.reading()?, &whole, NEAR)?;
        let mut print = DefaultHasher::new();
        diff.out.hash(&mut print);
        let mut notes = Vec::new();
        if local.uncommitted > 0 {
            notes.push(format!("{} not committed, which are not sent.", changed(local.uncommitted)));
        }
        if local.hook_off {
            notes.push("The repository's pre-push hook does not run: the folder is not one you trust.".into());
        }
        Ok(Some(Push {
            local,
            target: t.clone(),
            from: from.to_string(),
            subjects,
            files,
            notes,
            print: print.finish(),
        }))
    }

    /// The person said yes: pushes the commit that was shown. What to say of it.
    pub fn push(&self, p: &Push) -> Result<String, Unsent> {
        let l = &p.local;
        let again = |no: No| match no {
            No::Stopped => Unsent::Stopped,
            no => Unsent::Again(no.said()),
        };
        let over = |said: String| Err(Unsent::Over(said));
        match p.target.client.standing(&p.target.base, p.target.number) {
            Ok(standing) => {
                if let Some(said) = p.target.over(standing) {
                    return over(format!("{said}. Nothing was pushed."));
                }
            }
            Err(Trouble::Stopped) => return Err(Unsent::Stopped),
            Err(Trouble::Refused(said)) => return Err(Unsent::Again(said)),
            Err(Trouble::Away(said)) => {
                return Err(Unsent::Again(format!("The {} could not be asked about ({said}).", p.target.name())));
            }
            Err(Trouble::Busy(_)) => {
                return Err(Unsent::Again("The forge asks to be left alone for a while (its rate limit).".into()));
            }
            Err(Trouble::Missing) => {
                return over(format!("The {} is not there any more. Nothing was pushed.", p.target.name()));
            }
        }
        let how = self.how().map_err(again)?;
        if self.push_address(&how, &l.remote).map_err(again)? != l.secret {
            return over(format!(
                "The remote {} has another address now than the one you were shown, so nothing was pushed.",
                visible(&l.remote)
            ));
        }
        // A branch that is gone would be made anew, and one that moved holds what was not looked at.
        let there = self.there(&how, l).map_err(again)?;
        let pushed = format!("Pushed {} to {}.", brief(&l.head), visible(&l.branch));
        // The person pushed it by hand meanwhile, or an earlier try came through though its answer did not.
        if there.as_ref() == Some(&l.head) {
            return Ok(pushed);
        }
        if there.as_deref() != Some(p.from.as_str()) {
            return over(format!(
                "{} has moved on {} since the checks ran, so nothing was pushed. Bring its commits in (git pull), then /pr watch again.",
                visible(&l.branch),
                visible(&l.remote)
            ));
        }
        let r = self.send(&how, l).map_err(|no| match no {
            No::Stopped => Unsent::Over("Stopped while the fix was being sent: it may be on the remote.".to_string()),
            no => Unsent::Again(no.said()),
        })?;
        if !r.ok {
            return Err(Unsent::Again(format!("The fix was not pushed:\n{}", self.told(l, &r.err))));
        }
        Ok(pushed)
    }
}

fn first(lines: &[String]) -> String {
    let mut out = lines.iter().take(MOST_LINES).map(|l| l.trim().to_string()).collect::<Vec<_>>().join("\n");
    if lines.len() > MOST_LINES {
        out.push_str(&format!("\n… and {} more", lines.len() - MOST_LINES));
    }
    out
}

impl Push {
    /// The commit that goes, as people read it.
    pub fn commit(&self) -> &str {
        brief(&self.local.head)
    }

    /// The commit that goes, whole.
    pub fn head(&self) -> &str {
        &self.local.head
    }

    /// The commit the branch is at there now.
    pub fn from(&self) -> &str {
        &self.from
    }

    /// What the person is shown: each fact with its name.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let l = &self.local;
        let mut out = vec![
            ("Remote", format!("{}, {}", visible(&l.remote), l.address)),
            ("Branch", visible(&l.branch)),
            ("For", format!("{}, {}", self.target.name(), self.target.url)),
            (
                "Commits",
                format!(
                    "{} to send, up to {}\n{}",
                    count(self.subjects.len(), "commit"),
                    self.commit(),
                    first(&self.subjects)
                ),
            ),
            ("Files", first(&self.files)),
        ];
        out.extend(self.notes.iter().map(|n| ("Note", n.clone())));
        out
    }

    pub fn asks(&self) -> String {
        format!("Push the fix to {}?", self.target.name())
    }

    /// The question as text.
    pub fn words(&self) -> String {
        let mut out = self.asks();
        for (name, what) in self.lines() {
            out.push_str(&format!("\n  {name}: {}", what.replace('\n', "\n    ")));
        }
        out
    }

    /// The question as a face's card has it.
    pub fn card(&self) -> Value {
        json!({
            "asks": self.asks(), "commit": self.commit(), "commits": self.subjects.len(),
            "facts": self.lines().into_iter().map(|(name, text)| json!({"name": name, "text": text})).collect::<Vec<_>>(),
        })
    }
}
