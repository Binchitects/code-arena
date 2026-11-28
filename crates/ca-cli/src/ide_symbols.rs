//! The project's symbols by name (Go to Symbol in Workspace, Ctrl+T and "#" in Quick Open), from its code index.
//!
//! `symbols{q, limit}` is answered with `symbols{q, items: [{name, kind, container, path, line, col, end}], building}`:
//! the declarations whose names match what was typed, best first. They come from the folder's code index
//! ([`ca_tools::code_index`]), kept between runs in the data folder: the first question is answered at once from
//! what was kept, and again as the folder is looked at (only the files changed since are read again), in steps of
//! three seconds, each step answering the newest question asked meanwhile; `building` says more may come.
//! `index_state{key}` is answered with `index_state{key, files, building}`.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ca_tools::code_index::{self, CodeIndex};
use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, send};
use crate::ide_files::Side;

#[allow(unused_imports)] // The seam other areas read symbols by.
pub use ca_tools::code_index::{Sym, declarations, is_test, rank, score};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("symbols", Rule::Side), ("index_state", Rule::Side)];

    fn side(side: &Side, m: &Value) -> bool {
        let index = side.kept.of::<Index>();
        let code = index.code(side);
        let out = side.out().clone();
        if m["type"] == "index_state" {
            let key = m["key"].clone();
            tokio::task::spawn_blocking(move || {
                code.load();
                let files = code.state().files;
                send(&out, json!({"type": "index_state", "key": key, "files": files, "building": index.building()}));
            });
            return true;
        }
        let q = m["q"].as_str().unwrap_or("").to_string();
        let limit = m["limit"].as_u64().map_or(LIMIT, |l| (l as usize).clamp(1, MOST));
        tokio::task::spawn_blocking(move || {
            let answer = |q: &str, limit: usize| {
                let (items, building) = find(&index, q, limit);
                send(&out, json!({"type": "symbols", "q": q, "items": items, "building": building}));
            };
            // Begun (or kept for the scan's step) before the answer, so that one ending meanwhile still answers it.
            let scan = index.begin(&q, limit);
            code.load();
            answer(&q, limit);
            if !scan {
                return;
            }
            loop {
                let mut s = code.sync(Some(CAP));
                if !s.whole && !s.changed {
                    // Even looking at what is already read takes longer than a step: the rest is read in one go,
                    // or each step would stop at the same place.
                    s = code.sync(None);
                }
                let (asked, done) = index.step(s.whole);
                if let Some((q, limit)) = asked.filter(|_| s.changed || done) {
                    answer(&q, limit);
                }
                if done {
                    break;
                }
            }
        });
        true
    }
}

/// How many are listed when the face does not say, and the most it may ask for.
const LIMIT: usize = 100;
const MOST: usize = 1000;
/// How long a step of a scan may run, and how old a scan may be before the next question scans again.
const CAP: Duration = Duration::from_secs(3);
const FRESH: Duration = Duration::from_secs(5);

/// The folder's code index, and the scan under way.
#[derive(Default)]
pub struct Index {
    code: OnceLock<Arc<CodeIndex>>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    scanned: Option<Instant>,
    scanning: bool,
    /// The newest question asked while a scan ran: answered again when a step of it ends.
    asked: Option<(String, usize)>,
}

impl Index {
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The folder's index, kept in the data folder (the agent's code tools read the same one).
    fn code(&self, side: &Side) -> Arc<CodeIndex> {
        self.code.get_or_init(|| code_index::shared(side.workspace().root(), Some(&side.data))).clone()
    }

    /// Whether more may come: a scan runs (it runs on until it has read every file).
    fn building(&self) -> bool {
        self.held().scanning
    }

    /// Whether a scan is to be begun now by the one asking (none runs, and the last is old or was cut). A question
    /// asked while one runs is kept for its next step.
    fn begin(&self, q: &str, limit: usize) -> bool {
        let whole = self.code.get().is_some_and(|c| c.state().whole);
        let mut h = self.held();
        if h.scanning {
            h.asked = Some((q.to_string(), limit));
            return false;
        }
        let stale = !whole || h.scanned.is_none_or(|t| t.elapsed() > FRESH);
        if stale {
            h.scanning = true;
            h.asked = Some((q.to_string(), limit));
        }
        stale
    }

    /// A step of the scan ended: the question to answer again, and whether the scan is done (it read every file).
    fn step(&self, whole: bool) -> (Option<(String, usize)>, bool) {
        let mut h = self.held();
        if whole {
            h.scanning = false;
            h.scanned = Some(Instant::now());
            (h.asked.take(), true)
        } else {
            (h.asked.clone(), false)
        }
    }
}

/// The symbols that match what was typed, best first, and whether more may come (a scan runs or was cut).
pub fn find(index: &Index, q: &str, limit: usize) -> (Vec<Value>, bool) {
    let building = index.building();
    let Some(code) = index.code.get() else { return (Vec::new(), building) };
    let items = code.with(|files| {
        code_index::tools::find(files, q, limit)
            .into_iter()
            .map(|(path, s)| {
                json!({"name": s.name, "kind": s.kind, "container": s.container, "path": path, "line": s.line, "col": s.col, "end": s.end})
            })
            .collect()
    });
    (items, building)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn next(rx: &mut tokio::sync::broadcast::Receiver<String>) -> Value {
        let t = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("answer").expect("recv");
        serde_json::from_str(&t).expect("json")
    }

    #[tokio::test]
    async fn asked_by_name_the_folder_is_scanned_answered_again_and_kept_for_the_next_run() {
        let d = tempfile::tempdir().expect("temp");
        let data = tempfile::tempdir().expect("data");
        std::fs::create_dir_all(d.path().join("src")).expect("dir");
        std::fs::write(d.path().join("src/run.rs"), "pub fn run_tools_async() {}\nstruct Other;\n").expect("w");
        std::fs::write(d.path().join(".gitignore"), "gen/\n").expect("w");
        std::fs::create_dir_all(d.path().join("gen")).expect("dir");
        std::fs::write(d.path().join("gen/run.rs"), "fn run_tools_async() {}\n").expect("w");
        let ws = Arc::new(ca_workspace::Workspace::open(d.path(), &[]).expect("ws"));
        let (out, mut rx) = tokio::sync::broadcast::channel(16);
        let side = Side::new(ws.clone(), Arc::default(), out, None, data.path());
        assert!(side.handle(&json!({"type": "symbols", "q": "rta", "limit": 10})));
        let mut last = Value::Null;
        for _ in 0..2 {
            last = next(&mut rx).await;
            assert_eq!((last["type"].as_str(), last["q"].as_str()), (Some("symbols"), Some("rta")));
        }
        assert_eq!(last["building"], false);
        let want = json!([{"name": "run_tools_async", "kind": "function", "container": "", "path": "src/run.rs", "line": 1, "col": 8, "end": 1}]);
        assert_eq!(last["items"], want);
        assert!(side.handle(&json!({"type": "index_state", "key": 7})));
        assert_eq!(next(&mut rx).await, json!({"type": "index_state", "key": 7, "files": 1, "building": false}));
        // The next run answers its first question from the kept index, before it looks at the folder.
        let file = code_index::store_file(data.path(), ws.root());
        let kept = CodeIndex::new(ws.root(), Some(file));
        kept.load();
        let names: Vec<String> =
            kept.with(|f| code_index::tools::find(f, "rta", 5)).into_iter().map(|(_, s)| s.name).collect();
        assert_eq!(names, ["run_tools_async"]);
        // A window opened again, asked before any symbol: what is kept, and nothing being read.
        let (out, mut rx) = tokio::sync::broadcast::channel(16);
        let again = Side::new(ws, Arc::default(), out, None, data.path());
        assert!(again.handle(&json!({"type": "index_state", "key": "k"})));
        assert_eq!(next(&mut rx).await, json!({"type": "index_state", "key": "k", "files": 1, "building": false}));
    }
}
