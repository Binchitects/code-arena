//! The jobs the session follows, as the driver lists them (`jobs`): the agent's commands, the tasks and runs, the
//! debug sessions, the sub-agents, the schedules' runs, the Arena runs and the loops, each in the same shape. This
//! part keeps the list for the window's other parts (the Runs list, the PET, the mode switch) to read; the driver
//! keeps the jobs themselves, and `job_stop{id}` and `job_open{id}` act on one.

use floem::reactive::{RwSignal, SignalUpdate, SignalWith};
use serde_json::Value;

use crate::state::{Send, Ui};

/// A job as the driver lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    /// Its kind's name and its own store's id: `shell:3`, `sub-agent:SESSION/ID`.
    pub id: String,
    /// shell, task, debug, sub-agent, schedule, arena or loop.
    pub kind: String,
    pub title: String,
    /// running, waiting, completed, failed, interrupted or stopped.
    pub state: String,
    /// The mode it works in, where one applies, whether it may change files, and the folder it works in.
    pub mode: String,
    pub edits: bool,
    pub folder: String,
    pub owner: Option<String>,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub result: Option<String>,
    pub question: Option<String>,
    /// The number of the question it waits on, where it can be answered here (`job_answer{id, ask, answer}`).
    pub ask: Option<u64>,
    /// What the call it waits on was asked with (an edit's text), as the driver cut it; null else.
    pub arguments: Value,
    /// Of an edit it waits on, the first lines it would change, `-` and `+` before them; none from an older driver.
    pub change: Vec<String>,
    /// Another Code Arena that is open runs it.
    pub elsewhere: bool,
}

impl Job {
    pub fn of(v: &Value) -> Job {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let opt = |k: &str| v[k].as_str().map(str::to_string);
        Job {
            id: s("id"),
            kind: s("kind"),
            title: s("title"),
            state: s("state"),
            mode: v["scope"]["mode"].as_str().unwrap_or("").to_string(),
            edits: v["scope"]["edits"].as_bool().unwrap_or(false),
            folder: v["scope"]["folder"].as_str().unwrap_or("").to_string(),
            owner: opt("owner"),
            started_ms: v["started_ms"].as_u64(),
            ended_ms: v["ended_ms"].as_u64(),
            result: opt("result"),
            question: opt("question"),
            ask: v["ask"].as_u64(),
            arguments: v["arguments"].clone(),
            change: v["change"]
                .as_array()
                .map(|l| l.iter().filter_map(|l| l.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            elsewhere: v["elsewhere"] == true,
        }
    }
}

/// The jobs as last listed.
#[derive(Clone, Copy)]
pub struct Jobs {
    pub items: RwSignal<Vec<Job>>,
}

impl crate::ext::State for Jobs {
    fn new(ui: Ui) -> Self {
        Jobs { items: ui.scope.create_rw_signal(Vec::new()) }
    }
}

/// What it adds to the window's registries: nothing; the parts that show jobs read [`Jobs`].
pub fn register(_ui: Ui, _send: &Send) {}

/// The driver's list taken in. Left to the parts after it too.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if m["type"] == "jobs" {
        let items = listed(m);
        let st = ui.state::<Jobs>();
        if st.items.with_untracked(|i| *i != items) {
            st.items.set(items);
        }
    }
    false
}

/// The jobs a `jobs` message lists.
pub fn listed(m: &Value) -> Vec<Job> {
    m["items"].as_array().map(|a| a.iter().map(Job::of).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_drivers_list_is_read_whatever_kind_each_job_is() {
        let m = json!({"type": "jobs", "items": [
            {"id": "sub-agent:s1/yours-1", "kind": "sub-agent", "title": "Tidy the notes", "state": "interrupted",
             "scope": {"mode": "auto-edit", "folder": "/w", "edits": true}, "owner": "s1", "started_ms": 5,
             "ended_ms": 9, "result": "The IDE that ran it closed before it ended.", "question": null},
            {"id": "arena:r1", "kind": "arena", "title": "Triage", "state": "waiting", "question": "Approve?"},
            {"id": "schedule:n/r", "kind": "schedule", "title": "n", "state": "waiting", "question": "Allow?", "ask": 1,
             "arguments": {"path": "x.txt", "content": "hi\n"}, "change": ["+hi"]},
        ]});
        let all = listed(&m);
        assert_eq!(all.len(), 3);
        assert_eq!(
            all[0],
            Job {
                id: "sub-agent:s1/yours-1".into(),
                kind: "sub-agent".into(),
                title: "Tidy the notes".into(),
                state: "interrupted".into(),
                mode: "auto-edit".into(),
                edits: true,
                folder: "/w".into(),
                owner: Some("s1".into()),
                started_ms: Some(5),
                ended_ms: Some(9),
                result: Some("The IDE that ran it closed before it ended.".into()),
                question: None,
                ask: None,
                arguments: Value::Null,
                change: vec![],
                elsewhere: false,
            }
        );
        assert_eq!(all[1].state, "waiting");
        assert_eq!((all[1].mode.as_str(), all[1].question.as_deref()), ("", Some("Approve?")));
        assert_eq!((all[1].ask, all[2].ask), (None, Some(1)), "only one that can be answered here has its number");
        assert_eq!(all[2].arguments, json!({"path": "x.txt", "content": "hi\n"}), "what its call was asked with");
        assert_eq!((all[2].change.as_slice(), all[1].change.len()), (&["+hi".to_string()][..], 0));
        assert!(listed(&json!({"type": "jobs"})).is_empty());
    }
}
