//! The backlog in the IDE's driver: the reply to `backlog` (see `ide_plan`).

use serde_json::{Value, json};

/// The most tasks a `backlog` reply names.
const MOST_SAID: usize = 200;

/// The reply to the `backlog` message: the list's open tasks (in progress first), then the done, as the file holds them.
pub(crate) fn said(handle: &ca_tools::backlog::Handle, root: &std::path::Path) -> Value {
    match handle.view(root) {
        Err(e) => json!({"type": "backlog", "error": e}),
        Ok((list, f)) => {
            let mut tasks: Vec<&ca_tools::backlog::Task> = f.tasks.iter().collect();
            tasks.sort_by_key(|t| {
                (t.status != ca_tools::backlog::IN_PROGRESS, t.status == ca_tools::backlog::COMPLETED, t.id)
            });
            let open = f.tasks.iter().filter(|t| t.status != ca_tools::backlog::COMPLETED).count();
            let named: Vec<Value> = tasks
                .iter()
                .take(MOST_SAID)
                .map(|t| json!({"id": t.id, "subject": t.subject, "status": t.status, "owner": t.owner, "blockedBy": t.blocked_by}))
                .collect();
            json!({"type": "backlog", "list": list, "open": open, "total": f.tasks.len(), "tasks": named,
                "more": f.tasks.len().saturating_sub(MOST_SAID)})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_reply_names_the_open_tasks_first_and_says_why_it_cannot() {
        let dir = tempfile::tempdir().expect("temp");
        let h = ca_tools::backlog::Handle::default();
        h.bind(dir.path(), "s-1");
        h.set_clock(Arc::new(|| 1_000));
        let empty = said(&h, dir.path());
        assert_eq!(
            (empty["type"].as_str(), empty["open"].as_u64(), empty["total"].as_u64()),
            (Some("backlog"), Some(0), Some(0))
        );
        assert_eq!(empty["list"], "s-1");
        h.store(dir.path())
            .change(|f, at| {
                f.add(
                    &[
                        json!({"subject": "a"}),
                        json!({"subject": "b", "owner": "ann", "blockedBy": [1]}),
                        json!({"subject": "c"}),
                    ],
                    at,
                )?;
                f.update(&json!({"id": 3, "status": "in_progress"}), at)?;
                f.update(&json!({"id": 1, "status": "completed"}), at)?;
                Ok(())
            })
            .expect("kept");
        let v = said(&h, dir.path());
        let ids: Vec<u64> = v["tasks"].as_array().expect("tasks").iter().filter_map(|t| t["id"].as_u64()).collect();
        assert_eq!(ids, [3, 2, 1], "in progress, pending, done");
        assert_eq!((v["open"].as_u64(), v["total"].as_u64(), v["more"].as_u64()), (Some(2), Some(3), Some(0)));
        assert_eq!(v["tasks"][1]["owner"], "ann");
        // A file that is not a list is said, not hidden.
        std::fs::write(h.store(dir.path()).path(), "nope").expect("write");
        assert!(said(&h, dir.path())["error"].as_str().is_some_and(|e| e.contains("not read")));
    }
}
