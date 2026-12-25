//! A job: one piece of work the IDE follows, whatever started it (a command in the background, a task of
//! tasks.json, a run of a launch configuration or a debug session, a sub-agent, a schedule's run, an Arena agent's
//! run, a loop). Each kind keeps its own store; a `Job` is how every one of them is told to the faces, the same
//! way: the driver's `jobs` message is a list of these, as JSON.

use serde::{Deserialize, Serialize};

/// What kind of work it is, and so whose store it is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A command the agent runs with no time limit or in the background.
    Shell,
    /// A task of tasks.json or one found in the project.
    Task,
    /// A launch configuration run without debugging, or a debug session.
    Debug,
    /// A sub-agent: one the agent started, or a background task of the person's own.
    SubAgent,
    /// A run of one of this machine's schedules.
    Schedule,
    /// A run of one of the person's agents in Arena.
    Arena,
    /// A loop of the session's (`/loop`).
    Loop,
}

impl Kind {
    /// The kind's name, as in the JSON (`sub-agent`), which begins each job's id.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Shell => "shell",
            Kind::Task => "task",
            Kind::Debug => "debug",
            Kind::SubAgent => "sub-agent",
            Kind::Schedule => "schedule",
            Kind::Arena => "arena",
            Kind::Loop => "loop",
        }
    }
}

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    /// At work, but held until someone answers its question.
    Waiting,
    /// It ended well.
    Completed,
    /// It ended badly (an exit code, an error).
    Failed,
    /// What ran it ended before it did (the IDE closed or was killed): how it would have ended is not known.
    Interrupted,
    /// Someone stopped it.
    Stopped,
}

impl State {
    /// It has ended, however.
    pub fn ended(self) -> bool {
        !matches!(self, State::Running | State::Waiting)
    }
}

/// What a job may do: the mode it works in, the folder it works in, and whether it may change files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// plan, ask, auto-edit or yolo; empty where no mode applies (a task, a run).
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub edits: bool,
}

/// One job, as the faces read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// Its kind's name, a colon, and its own store's id for it (`shell:3`, `task:build`, `schedule:nightly/RUN`):
    /// one id for one job, whichever kind it is.
    pub id: String,
    pub kind: Kind,
    /// What it is, in a line: the command, the task's label, the sub-agent's title.
    pub title: String,
    #[serde(default)]
    pub scope: Scope,
    pub state: State,
    /// The session it belongs to, when it belongs to one.
    #[serde(default)]
    pub owner: Option<String>,
    /// When it began and ended, in milliseconds since 1970; none when its store does not say.
    #[serde(default)]
    pub started_ms: Option<u64>,
    #[serde(default)]
    pub ended_ms: Option<u64>,
    /// How it ended, in a line ("exit code 2", the sub-agent's error), or how it goes.
    #[serde(default)]
    pub result: Option<String>,
    /// What it waits to be told, while it waits.
    #[serde(default)]
    pub question: Option<String>,
    /// The number of the question it waits on, where it can be answered here (`job_answer{id, ask}`): an answer
    /// carries it, so a late or repeated one never settles the question that follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<u64>,
    /// What the call it waits on was asked with (an edit's content, a command's), cut as the turn's question shows
    /// it, while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<serde_json::Value>,
    /// Of an edit it waits on, the first lines it would change as the terminal's question shows them (`line 12`, `-old`,
    /// `+new`), with how many more there are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change: Vec<String>,
    /// Another Code Arena that is open runs it: this list only shows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
}

impl Job {
    /// A job of `kind` whose own store calls it `own`: its id is `kind:own`.
    pub fn new(kind: Kind, own: &str, title: impl Into<String>, state: State) -> Job {
        Job {
            id: format!("{}:{own}", kind.name()),
            kind,
            title: title.into(),
            scope: Scope::default(),
            state,
            owner: None,
            started_ms: None,
            ended_ms: None,
            result: None,
            question: None,
            ask: None,
            arguments: None,
            change: Vec::new(),
            elsewhere: false,
        }
    }

    /// The id its own store gives it, and its kind: what `id` is made of.
    pub fn own_id(id: &str) -> Option<(Kind, &str)> {
        let (kind, own) = id.split_once(':')?;
        let kind = [Kind::Shell, Kind::Task, Kind::Debug, Kind::SubAgent, Kind::Schedule, Kind::Arena, Kind::Loop]
            .into_iter()
            .find(|k| k.name() == kind)?;
        Some((kind, own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_read_by_the_faces_with_these_names() {
        let mut j = Job::new(Kind::SubAgent, "c1", "Read the notes", State::Interrupted);
        j.scope = Scope { mode: "plan".into(), folder: "/w".into(), edits: false };
        j.owner = Some("s1".into());
        j.started_ms = Some(5);
        let v = serde_json::to_value(&j).expect("json");
        assert_eq!(
            v,
            serde_json::json!({"id": "sub-agent:c1", "kind": "sub-agent", "title": "Read the notes",
                "scope": {"mode": "plan", "folder": "/w", "edits": false}, "state": "interrupted", "owner": "s1",
                "started_ms": 5, "ended_ms": null, "result": null, "question": null})
        );
        assert_eq!(serde_json::from_value::<Job>(v).expect("back"), j);
        for (s, name) in [
            (State::Running, "running"),
            (State::Waiting, "waiting"),
            (State::Completed, "completed"),
            (State::Failed, "failed"),
            (State::Stopped, "stopped"),
        ] {
            assert_eq!(serde_json::to_value(s).expect("json"), serde_json::json!(name));
        }
        assert!(State::Stopped.ended() && !State::Waiting.ended());
    }

    #[test]
    fn an_id_says_its_kind_and_its_stores_own_id() {
        assert_eq!(
            Job::own_id("schedule:nightly/20261129-090000.123"),
            Some((Kind::Schedule, "nightly/20261129-090000.123"))
        );
        assert_eq!(Job::own_id("task:a: b"), Some((Kind::Task, "a: b")));
        assert_eq!(Job::own_id("sub-agent:yours-1"), Some((Kind::SubAgent, "yours-1")));
        assert_eq!(Job::own_id("nothing:1"), None);
        assert_eq!(Job::own_id("shell"), None);
    }
}
