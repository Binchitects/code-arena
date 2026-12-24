//! The backlog in the IDE's driver (`ide_plan` hands its messages here): the page's board reads it and the person
//! changes it there, also while a turn runs. The list is the `backlog` tool's own file, changed under its lock and by
//! its rules.
//!
//! - `backlog{list?}`: answered by `backlog{list, own, open, total, tasks, more, lists}`. `list` is the one named, else
//!   the session's (`own`). `tasks` are the open first, those in progress before them, at most 200:
//!   `{id, subject, status, owner, blockedBy, updated, description?, notes?, cut?}`; `cut: true` where the long texts are
//!   left out because the reply is long enough. `lists` is `[{name, open, mine}]`, the project's lists. Or
//!   `backlog{list, error, lists}`.
//! - `backlog_add{list?, subject, description?}`, `backlog_update{list?, id, updated, status?, subject?, description?,
//!   owner?, blockedBy?}`, `backlog_remove{list?, id, updated}`: `updated` is the task's as the face read it, and a task
//!   changed since is left as it is. Each is answered by `backlog` to every face; one that could not be done says why
//!   first, under its own name: `{list, id?, error}`.

use std::path::Path;
use std::sync::Mutex;

use ca_tools::backlog::{COMPLETED, Handle, IN_PROGRESS, Task};
use serde_json::{Map, Value, json};

use crate::ide_ext::{Shared, kind, send};

/// The most tasks a `backlog` reply names.
const MOST_SAID: usize = 200;
/// The characters of descriptions and notes a reply holds at most.
const MOST_TEXT: usize = 100_000;

/// Whether `/backlog` is the chat's own: not when a command or a skill of the person's or the project's has that name.
pub(crate) fn is_ours(sources: &[ca_agent::library::Source]) -> bool {
    let lib = ca_agent::library::load(sources);
    !lib.commands.iter().any(|c| c.name == "backlog") && !lib.skills.iter().any(|s| s.name == "backlog")
}

/// Answers a message of the backlog's (whether it is one). Off the driver's loop: the list's lock may be waited for.
pub(crate) fn answer(sh: &Shared, m: &Value) -> bool {
    if !matches!(kind(m), "backlog" | "backlog_add" | "backlog_update" | "backlog_remove") {
        return false;
    }
    let (sh, m) = (sh.clone(), m.clone());
    tokio::task::spawn_blocking(move || {
        // One at a time: a list read before a change is not said after it.
        static TURN: Mutex<()> = Mutex::new(());
        let _held = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for v in answers(&sh.backlog, sh.workspace.root(), &m) {
            send(&sh.out, v);
        }
    });
    true
}

/// What `m` is answered with, once done.
fn answers(handle: &Handle, root: &Path, m: &Value) -> Vec<Value> {
    let named = m["list"].as_str().map(str::trim).filter(|l| !l.is_empty());
    let mut out = Vec::new();
    if kind(m) != "backlog"
        && let Err(e) = change(handle, root, named, m)
    {
        let list = named.map_or_else(|| handle.list(), str::to_string);
        let why = ca_tools::backlog::for_a_person(&e);
        out.push(json!({"type": kind(m), "list": list, "id": m["id"], "error": why}));
    }
    out.push(said(handle, root, named));
    out
}

/// The person's change, made as the tool makes its own.
fn change(handle: &Handle, root: &Path, named: Option<&str>, m: &Value) -> Result<(), String> {
    let list = named.map_or_else(|| handle.list(), str::to_string);
    if !handle.has_list(root, &list) {
        return Err(format!("There is no list {list} in this project."));
    }
    let store = handle.store_of(root, &list);
    let fields = |keys: &[&str]| {
        let of = keys.iter().filter(|k| !m[**k].is_null()).map(|k| ((*k).to_string(), m[*k].clone()));
        of.collect::<Map<String, Value>>()
    };
    if kind(m) == "backlog_add" {
        let task = Value::Object(fields(&["subject", "description"]));
        return store.change(|f, at| f.add(&[task], at).map(|_| ()));
    }
    let id = m["id"].as_u64().ok_or("Say which task.")?;
    store.change(|f, at| {
        let task = f.tasks.iter().find(|t| t.id == id).ok_or_else(|| format!("Task #{id} is no more."))?;
        // By the second: two changes within one are not told apart.
        if m["updated"].as_i64() != Some(task.updated) {
            return Err(format!("Task #{id} was changed meanwhile: look at it again."));
        }
        if kind(m) == "backlog_remove" {
            return f.remove(id).map(|_| ());
        }
        let mut args = fields(&["status", "subject", "description", "owner", "blockedBy"]);
        args.insert("id".into(), json!(id));
        f.update(&Value::Object(args), at).map(|_| ())
    })
}

/// The project's lists, each with its open tasks (none said of a file that cannot be read).
fn lists(handle: &Handle, root: &Path) -> Value {
    let own = handle.list();
    let of = |name: String| {
        let f = handle.store_of(root, &name).read().ok();
        let open = f.map(|f| f.tasks.iter().filter(|t| t.status != COMPLETED).count());
        json!({"name": name, "open": open, "mine": name == own})
    };
    handle.lists(root).into_iter().map(of).collect()
}

/// The reply to the `backlog` message: the open tasks (in progress first), then the done, as the file holds them.
fn said(handle: &Handle, root: &Path, named: Option<&str>) -> Value {
    let own = handle.list();
    let list = named.map_or_else(|| own.clone(), ca_tools::backlog::clean_name);
    let f = match handle.store_of(root, &list).read() {
        Err(e) => return json!({"type": "backlog", "list": list, "error": e, "lists": lists(handle, root)}),
        Ok(f) => f,
    };
    let mut tasks: Vec<&Task> = f.tasks.iter().collect();
    tasks.sort_by_key(|t| (t.status != IN_PROGRESS, t.status == COMPLETED, t.id));
    let open = f.tasks.iter().filter(|t| t.status != COMPLETED).count();
    let mut left = MOST_TEXT;
    let named: Vec<Value> = tasks.iter().take(MOST_SAID).map(|t| task(t, &mut left)).collect();
    json!({"type": "backlog", "list": list, "own": list == own, "open": open, "total": f.tasks.len(), "tasks": named,
        "more": f.tasks.len().saturating_sub(MOST_SAID), "lists": lists(handle, root)})
}

fn task(t: &Task, left: &mut usize) -> Value {
    let mut v = json!({"id": t.id, "subject": t.subject, "status": t.status, "owner": t.owner,
        "blockedBy": t.blocked_by, "updated": t.updated});
    let notes = t.notes.as_deref().unwrap_or("");
    let long = t.description.chars().count() + notes.chars().count();
    if long > *left {
        v["cut"] = json!(true);
        return v;
    }
    *left -= long;
    if !t.description.is_empty() {
        v["description"] = json!(t.description);
    }
    if !notes.is_empty() {
        v["notes"] = json!(notes);
    }
    v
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
        let empty = said(&h, dir.path(), None);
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
        let v = said(&h, dir.path(), None);
        let ids: Vec<u64> = v["tasks"].as_array().expect("tasks").iter().filter_map(|t| t["id"].as_u64()).collect();
        assert_eq!(ids, [3, 2, 1], "in progress, pending, done");
        assert_eq!((v["open"].as_u64(), v["total"].as_u64(), v["more"].as_u64()), (Some(2), Some(3), Some(0)));
        assert_eq!(v["tasks"][1]["owner"], "ann");
        // A file that is not a list is said, not hidden.
        std::fs::write(h.store(dir.path()).path(), "nope").expect("write");
        assert!(said(&h, dir.path(), None)["error"].as_str().is_some_and(|e| e.contains("not read")));
    }
    fn ask(h: &Handle, dir: &Path, m: Value) -> (Option<String>, Value) {
        let mut all = answers(h, dir, &m);
        let list = all.pop().expect("the list");
        assert_eq!(list["type"], "backlog");
        (all.pop().and_then(|e| e["error"].as_str().map(str::to_string)), list)
    }

    #[test]
    fn a_task_is_added_moved_and_removed_by_the_tools_rules_and_one_changed_meanwhile_is_left() {
        let dir = tempfile::tempdir().expect("temp");
        let h = Handle::default();
        h.bind(dir.path(), "s-1");
        let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000));
        let clock = now.clone();
        h.set_clock(Arc::new(move || clock.load(std::sync::atomic::Ordering::SeqCst)));
        let add = |s: &str| ask(&h, dir.path(), json!({"type": "backlog_add", "subject": s, "description": "why"}));
        assert_eq!(add("a").0, None);
        let (e, v) = add("b");
        assert_eq!((e, v["tasks"][1]["subject"].as_str(), v["own"].as_bool()), (None, Some("b"), Some(true)));
        assert_eq!(
            (v["tasks"][0]["updated"].as_i64(), v["tasks"][0]["description"].as_str()),
            (Some(1_000), Some("why"))
        );
        assert!(add("  ").0.expect("why").contains("subject"));

        now.store(1_005, std::sync::atomic::Ordering::SeqCst);
        let to = |id: u64, updated: i64, status: &str| {
            ask(&h, dir.path(), json!({"type": "backlog_update", "id": id, "updated": updated, "status": status}))
        };
        let (e, v) = to(1, 1_000, "in_progress");
        assert_eq!((e, v["tasks"][0]["updated"].as_i64()), (None, Some(1_005)));
        // As it was read before that move: the board is behind, and the list it is given shows what stands.
        let (e, v) = to(1, 1_000, "completed");
        assert!(e.expect("why").contains("changed meanwhile"));
        assert_eq!(v["tasks"][0]["status"], "in_progress");
        assert!(to(2, 1_000, "in_progress").0.expect("why").contains("one task at a time"));
        // The rule is said to the person, without what the tool tells the agent to do and to leave.
        ask(&h, dir.path(), json!({"type": "backlog_update", "id": 2, "updated": 1_000, "blockedBy": [1]}));
        assert_eq!(
            to(2, 1_005, "completed").0.as_deref(),
            Some("task #2 cannot be completed while it waits for: #1 a. Finish those first.")
        );
        let remove =
            |updated: Value| ask(&h, dir.path(), json!({"type": "backlog_remove", "id": 2, "updated": updated})).0;
        assert!(remove(Value::Null).is_some(), "a face that does not say what it read changes nothing");
        assert_eq!(remove(json!(1_005)), None);
        assert!(remove(json!(1_000)).expect("why").contains("no more"));
    }

    #[test]
    fn another_list_of_the_project_is_read_and_changed_by_its_name_and_none_is_made() {
        let dir = tempfile::tempdir().expect("temp");
        let h = Handle::default();
        h.bind(dir.path(), "s-1");
        h.store_of(dir.path(), "team").change(|f, at| f.add(&[json!({"subject": "x"})], at)).expect("kept");
        let (e, v) = ask(&h, dir.path(), json!({"type": "backlog_add", "list": "team", "subject": "y"}));
        assert_eq!(
            (e, v["list"].as_str(), v["own"].as_bool(), v["open"].as_u64()),
            (None, Some("team"), Some(false), Some(2))
        );
        assert_eq!(
            v["lists"],
            json!([{"name": "s-1", "open": 0, "mine": true}, {"name": "team", "open": 2, "mine": false}])
        );
        for name in ["other", "../team", "../../x"] {
            let (e, _) = ask(&h, dir.path(), json!({"type": "backlog_add", "list": name, "subject": "y"}));
            assert!(e.expect("why").contains("no list"), "{name}");
        }
        let kept: Vec<_> = std::fs::read_dir(dir.path().join(".code-arena/backlog")).expect("dir").flatten().collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
    }

    #[test]
    fn a_shared_list_is_found_and_changed_among_the_lists_of_many_sessions() {
        let dir = tempfile::tempdir().expect("temp");
        let h = Handle::default();
        h.bind(dir.path(), "s-me");
        let add = |list: &str| {
            h.store_of(dir.path(), list).change(|f, at| f.add(&[json!({"subject": "x"})], at)).expect("kept");
        };
        for n in 0..60 {
            add(&format!("s-{n:02}"));
        }
        add("team");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
        for n in 0..60 {
            let f = std::fs::OpenOptions::new().write(true).open(h.store_of(dir.path(), &format!("s-{n:02}")).path());
            f.expect("open").set_modified(old).expect("time");
        }
        let (e, v) = ask(&h, dir.path(), json!({"type": "backlog_add", "list": "team", "subject": "y"}));
        assert_eq!((e, v["open"].as_u64()), (None, Some(2)));
        let names: Vec<&str> =
            v["lists"].as_array().expect("lists").iter().filter_map(|l| l["name"].as_str()).collect();
        assert_eq!(names.len(), ca_tools::backlog::MOST_LISTS);
        assert!(names.contains(&"team") && names.contains(&"s-me"), "{names:?}");
        // One not named in the reply is still there to be changed.
        let left = (0..60).map(|n| format!("s-{n:02}")).find(|n| !names.contains(&n.as_str())).expect("one left out");
        assert_eq!(ask(&h, dir.path(), json!({"type": "backlog_add", "list": left, "subject": "y"})).0, None);
    }

    #[test]
    fn a_long_list_is_said_without_all_its_long_texts() {
        let dir = tempfile::tempdir().expect("temp");
        let h = Handle::default();
        h.bind(dir.path(), "s-1");
        for _ in 0..3 {
            let task = json!({"subject": "s", "description": "d".repeat(1_000)});
            h.store(dir.path()).change(|f, at| f.add(&vec![task; 50], at)).expect("kept");
        }
        let v = said(&h, dir.path(), None);
        let tasks = v["tasks"].as_array().expect("tasks");
        assert_eq!(tasks.len(), 150);
        assert!(tasks[0]["description"].is_string() && tasks[0]["cut"].is_null());
        assert!(tasks[149]["description"].is_null() && tasks[149]["cut"] == true);
        assert!(v.to_string().len() < 2 * MOST_TEXT);
    }
}
