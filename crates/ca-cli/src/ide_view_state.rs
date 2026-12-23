//! The workbench's look kept for a folder, and its mode: Workflow (the Automation view and the chat first) or
//! Coding (the editor's). Both modes share what is open (the editors, the tabs, the draft); each has its own layout
//! (where the views are, the groups hidden, the parts' sizes), so a switch swaps only that.
//!
//! The faces send and are sent the look flat, as a face has it (`keep_view_state{state}`, `state.view_state`), with
//! the mode it is a look of (`workbench_mode`); here it is kept in an envelope, one file per folder:
//! `{version, mode, shared: {editors, tabs, active, groups, draft, …}, layouts: {workflow, coding: {dock, hidden,
//! sizes}}}`. A file kept before the modes (flat, no version) is read as the coding layout. The file is written to
//! a temporary one and renamed over it, so a crash mid-write leaves the one before. One over [`MAX`], or one that
//! is not a look, is moved aside to `.bad`: the defaults are shown, and the faces say so (`view_state_problem`). One
//! that cannot be read (the system's error) is left as it is and not written over while this session holds it.
//!
//! The file is read once (the first time the folder's look is asked for) and held here: `state` reads it from
//! memory, and every keep is written through, off the driver's loop ([`write_kept`]).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use crate::ide_ext::Kept;

/// The most a folder's look may take on disk.
pub const MAX: u64 = 1 << 20;
/// The envelope's form.
const VERSION: u64 = 1;
/// What in a face's look is the mode's own; the rest is shared by both modes.
const OWN: [&str; 3] = ["dock", "hidden", "sizes"];
/// The workbench's modes. `state.mode` stays the permission mode: this is `workbench_mode`.
pub const MODES: [&str; 2] = ["workflow", "coding"];
/// A folder's mode before one is chosen, and the mode of a look kept before the modes.
const FIRST_MODE: &str = "coding";

/// A folder's look as it is kept.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    mode: String,
    shared: Map<String, Value>,
    /// By mode: the mode's own part (`OWN`).
    layouts: Map<String, Value>,
}

impl Default for Look {
    fn default() -> Look {
        Look { mode: FIRST_MODE.into(), shared: Map::new(), layouts: Map::new() }
    }
}

impl Look {
    /// A look as the faces send it, split: the mode it is of (none: coding), what is shared, and the mode's own part.
    fn split(flat: &Map<String, Value>) -> (String, Map<String, Value>, Map<String, Value>) {
        let mode = mode_of(&flat.get("workbench_mode").cloned().unwrap_or(Value::Null)).unwrap_or(FIRST_MODE);
        let (mut shared, mut own) = (Map::new(), Map::new());
        for (k, v) in flat {
            if OWN.contains(&k.as_str()) {
                own.insert(k.clone(), v.clone());
            } else if k != "workbench_mode" {
                shared.insert(k.clone(), v.clone());
            }
        }
        (mode.to_string(), shared, own)
    }

    /// The look read from what the file holds: an envelope, or a flat look kept before the modes (as coding's).
    fn from_kept(v: Value) -> Result<Look, String> {
        let Value::Object(o) = v else { return Err("it is not a layout".into()) };
        match o.get("version") {
            None => {
                let (_, shared, own) = Look::split(&o);
                let mut layouts = Map::new();
                layouts.insert(FIRST_MODE.into(), Value::Object(own));
                Ok(Look { mode: FIRST_MODE.into(), shared, layouts })
            }
            Some(n) if n.as_u64() == Some(VERSION) => {
                let mode = o.get("mode").and_then(mode_of).unwrap_or(FIRST_MODE).to_string();
                let shared = o.get("shared").and_then(Value::as_object).cloned().unwrap_or_default();
                let layouts = o
                    .get("layouts")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter(|(m, l)| MODES.contains(&m.as_str()) && l.is_object())
                    .map(|(m, l)| (m.clone(), l.clone()))
                    .collect();
                Ok(Look { mode, shared, layouts })
            }
            Some(n) => Err(format!("it is kept in a form this version does not read (version {n})")),
        }
    }

    fn to_kept(&self) -> Value {
        json!({"version": VERSION, "mode": self.mode, "shared": self.shared, "layouts": self.layouts})
    }

    /// The look of its mode, flat, as the faces read it.
    fn flat(&self) -> Value {
        let mut v = self.shared.clone();
        if let Some(Value::Object(own)) = self.layouts.get(&self.mode) {
            v.extend(own.clone());
        }
        Value::Object(v)
    }
}

/// A mode by its name, when it is one.
pub fn mode_of(v: &Value) -> Option<&'static str> {
    MODES.into_iter().find(|m| v.as_str() == Some(m))
}

/// A folder's look, held once read: the folder, the look, what went wrong reading it (said in every `state` until
/// the look is kept again), and whether the file could not be read (then it is not written over).
#[derive(Default)]
pub struct Held(Mutex<Option<Holding>>);

type Holding = (PathBuf, Look, Option<String>, bool);

/// Where the workbench's look for a folder is kept: the data folder's `ide/`, one file per folder, named by the
/// folder's path (FNV-1a, so the same folder finds it again).
pub fn file_of(data: &Path, root: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    data.join("ide").join(format!("{h:016x}.json"))
}

/// The look the file holds, or the default and why, and whether the file could not be read: a file over [`MAX`],
/// or one that is not a look, moved aside (over the one moved aside before); one the system could not read left.
fn read(file: &Path) -> (Look, Option<String>, bool) {
    let bytes = match std::fs::metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Look::default(), None, false),
        Ok(m) if m.len() > MAX => Err(format!("it is larger than {} KiB", MAX / 1024)),
        _ => match std::fs::read(file) {
            Ok(b) => Ok(b),
            Err(e) => {
                let said = format!(
                    "The layout kept for this folder could not be read ({e}): it is left as it is and not written \
                     over, and the default layout is shown."
                );
                return (Look::default(), Some(said), true);
            }
        },
    };
    let read =
        bytes.and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string())).and_then(Look::from_kept);
    match read {
        Ok(look) => (look, None, false),
        Err(why) => {
            let bad = file.with_extension("json.bad");
            let moved = match std::fs::rename(file, &bad) {
                Ok(()) => format!("it was moved to {}", bad.display()),
                Err(e) => format!("it could not be moved aside ({e})"),
            };
            let said = format!(
                "The layout kept for this folder could not be used ({why}): {moved}, and the default layout is shown."
            );
            (Look::default(), Some(said), false)
        }
    }
}

/// The look as it is written, or why it is not: one over [`MAX`] is not kept.
fn text_of(look: &Look) -> Result<String, String> {
    let text = serde_json::to_string_pretty(&look.to_kept()).unwrap_or_default();
    if text.len() as u64 > MAX {
        return Err(format!("it is larger than {} KiB", MAX / 1024));
    }
    Ok(text)
}

/// The look to write next: the latest kept, its file and what is said when it cannot be written (one kept meanwhile
/// takes its place, so the file ends as the last look kept). Written off the driver's loop ([`write_kept`]): a slow
/// disk holds no turn and no other message.
#[derive(Default)]
pub struct Writes {
    next: Mutex<Option<(PathBuf, String, &'static str)>>,
    /// Held while a look is written: one at a time.
    writing: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The latest look kept and not yet written, written now (the driver calls it off its loop after each keep, and once
/// more before `bye`, which waits for one being written). Why it was not, as the person is told it.
pub fn write_kept(kept: &Kept) -> Result<(), String> {
    let w = kept.of::<Writes>();
    let _one = lock(&w.writing);
    let Some((file, text, why)) = lock(&w.next).take() else { return Ok(()) };
    replace(&file, &text).map_err(|e| format!("{why}: {e}"))
}

/// The look to be written next (by [`write_kept`]).
fn write_soon(kept: &Kept, file: &Path, text: String, why: &'static str) {
    *lock(&kept.of::<Writes>().next) = Some((file.to_path_buf(), text, why));
}

/// `text` written to a temporary file beside `file`, flushed to the disk and renamed over it, so a crash or a power
/// cut mid-write leaves the one before. The temporary file is this process's own: two IDEs under one data folder never
/// write the same one.
pub fn replace(file: &Path, text: &str) -> Result<(), String> {
    let dir = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = file.with_extension(format!("json.{}.tmp", std::process::id()));
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        // A pipe in its place (a test's slow disk) holds nothing to flush.
        if f.metadata()?.is_file() {
            f.sync_all()?;
        }
        std::fs::rename(&tmp, file)
    });
    written.map(|()| ca_core::durable::sync_dir(dir)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// The folder's look in hand, read from its file the first time (or when the folder is another). `f` is given the
/// file to write, none when it could not be read.
fn with<T>(
    kept: &Kept,
    data: &Path,
    root: &Path,
    f: impl FnOnce(Option<&Path>, &mut Look, &mut Option<String>) -> T,
) -> T {
    let held = kept.of::<Held>();
    let mut g = match held.0.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    let file = file_of(data, root);
    if g.as_ref().is_none_or(|(at, ..)| *at != file) {
        let (look, problem, unread) = read(&file);
        *g = Some((file.clone(), look, problem, unread));
    }
    let (_, look, problem, unread) = g.as_mut().expect("read just now");
    f((!*unread).then_some(file.as_path()), look, problem)
}

/// The look's fields of `state`: `workbench_mode`, `view_state` (the mode's look, flat), `view_layouts` (each mode's
/// own part, for a face that swaps them itself) and `view_state_problem` when the kept look could not be used.
pub fn put(kept: &Kept, data: &Path, root: &Path, v: &mut Value) {
    with(kept, data, root, |_, look, problem| {
        v["workbench_mode"] = json!(look.mode);
        v["view_state"] = look.flat();
        v["view_layouts"] = Value::Object(look.layouts.clone());
        v["view_state_problem"] = json!(problem);
    });
}

/// A face's look kept (`keep_view_state{state}`): what is shared, and the own part of the mode it says it is of
/// (none: coding), whatever mode is chosen now (a face's look may come a moment after a switch). It is held at once
/// and written by [`write_kept`].
pub fn keep(kept: &Kept, data: &Path, root: &Path, flat: &Value) -> Result<(), String> {
    let Some(flat) = flat.as_object() else { return Err("it is not a layout".into()) };
    with(kept, data, root, |file, look, problem| {
        let (mode, shared, own) = Look::split(flat);
        let mut now = look.clone();
        now.shared = shared;
        now.layouts.insert(mode, Value::Object(own));
        // A file that could not be read is not written over: the look is held for this session only.
        if let Some(file) = file {
            write_soon(kept, file, text_of(&now)?, "The layout was not kept");
            *problem = None;
        }
        *look = now;
        Ok(())
    })
}

/// The folder's mode chosen (`workbench_mode{mode}`): what the faces are told, and why it is not kept on disk when
/// that is known now (the mode is chosen all the same). It is written by [`write_kept`].
pub fn switch(kept: &Kept, data: &Path, root: &Path, mode: &Value) -> Result<(Value, Option<String>), String> {
    let Some(mode) = mode_of(mode) else { return Err(format!("{mode} is not a mode: workflow or coding")) };
    let unkept = with(kept, data, root, |file, look, _| {
        look.mode = mode.to_string();
        let Some(file) = file else {
            return Some("The mode was not kept for the next start: the layout kept could not be read.".to_string());
        };
        let why = "The mode was not kept for the next start";
        text_of(look).map(|text| write_soon(kept, file, text, why)).err().map(|e| format!("{why}: {e}"))
    });
    Ok((json!({"type": "workbench_mode", "mode": mode}), unkept))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look kept and written, as the driver writes it once the keep is answered.
    fn keep(kept: &Kept, data: &Path, root: &Path, flat: &Value) -> Result<(), String> {
        let kept_now = super::keep(kept, data, root, flat);
        write_kept(kept).expect("written");
        kept_now
    }

    fn switch(kept: &Kept, data: &Path, root: &Path, mode: &Value) -> Result<(Value, Option<String>), String> {
        let chosen = super::switch(kept, data, root, mode);
        write_kept(kept).expect("written");
        chosen
    }

    /// A keep is held at once and written apart from it: while a write takes its time (the disk slow), more looks
    /// are kept and read back, and the file then ends as the last one kept, written once.
    #[test]
    fn a_look_is_held_at_once_and_the_last_one_kept_is_written_after() {
        let data = tempfile::tempdir().expect("data");
        let (kept, root) = (Kept::default(), Path::new("/work"));
        let file = file_of(data.path(), root);
        let slow = kept.of::<Writes>();
        let writing = lock(&slow.writing);
        for n in 0..3 {
            super::keep(&kept, data.path(), root, &json!({"draft": n})).expect("held");
            assert_eq!(state(&kept, data.path(), root)["view_state"]["draft"], n);
        }
        let (told, unkept) = super::switch(&kept, data.path(), root, &json!("workflow")).expect("chosen");
        assert_eq!((told["mode"].as_str(), unkept), (Some("workflow"), None));
        assert!(!file.exists(), "nothing written while the write before holds");
        drop(writing);
        write_kept(&kept).expect("written");
        let v = state(&Kept::default(), data.path(), root);
        assert_eq!((&v["workbench_mode"], &v["view_state"]["draft"]), (&json!("workflow"), &json!(2)));
        // Nothing more to write: the file is left as it is.
        std::fs::remove_file(&file).expect("rm");
        write_kept(&kept).expect("nothing");
        assert!(!file.exists());
        // A write that fails says so, as the person reads it.
        std::fs::create_dir_all(&file).expect("in the way");
        super::keep(&kept, data.path(), root, &json!({"draft": 3})).expect("held");
        let e = write_kept(&kept).expect_err("a folder where the file goes");
        assert!(e.starts_with("The layout was not kept: "), "{e}");
    }

    fn state(kept: &Kept, data: &Path, root: &Path) -> Value {
        let mut v = json!({});
        put(kept, data, root, &mut v);
        v
    }

    #[test]
    fn the_workbenchs_look_is_kept_for_its_folder() {
        let data = tempfile::tempdir().expect("data");
        let kept = Kept::default();
        let look = json!({"editors": ["a.rs"], "dock": {"root": 1}});
        keep(&kept, data.path(), Path::new("/work/one"), &look).expect("kept");
        let file = file_of(data.path(), Path::new("/work/one"));
        assert_ne!(file, file_of(data.path(), Path::new("/work/two")), "another folder, another file");
        // Read again by another driver, from the file alone.
        assert_eq!(state(&Kept::default(), data.path(), Path::new("/work/one"))["view_state"], look);
        let beside = std::fs::read_dir(file.parent().expect("dir")).expect("dir").flatten().map(|e| e.path());
        assert_eq!(beside.collect::<Vec<_>>(), [file], "written by a rename, nothing left beside it");
    }

    #[test]
    fn each_mode_has_its_own_layout_and_both_share_what_is_open() {
        let data = tempfile::tempdir().expect("data");
        let (kept, root) = (Kept::default(), Path::new("/work"));
        let coding = json!({"editors": ["a.rs"], "draft": "hi", "dock": {"c": 1}, "hidden": [4], "sizes": {"2": 300}});
        keep(&kept, data.path(), root, &coding).expect("kept");
        let told = switch(&kept, data.path(), root, &json!("workflow")).expect("switched");
        assert_eq!(told, (json!({"type": "workbench_mode", "mode": "workflow"}), None));
        // Workflow has no layout of its own yet: only what is shared.
        let v = state(&kept, data.path(), root);
        assert_eq!(v["workbench_mode"], "workflow");
        assert_eq!(v["view_state"], json!({"editors": ["a.rs"], "draft": "hi"}));
        // Workflow's look kept: coding's layout stays as it was, and a look kept late for coding goes to coding.
        let flow = json!({"workbench_mode": "workflow", "editors": ["a.rs", "b.rs"], "draft": "hi", "dock": {"w": 1}});
        keep(&kept, data.path(), root, &flow).expect("kept");
        let v = state(&Kept::default(), data.path(), root);
        assert_eq!(v["view_state"], json!({"editors": ["a.rs", "b.rs"], "draft": "hi", "dock": {"w": 1}}));
        assert_eq!(v["view_layouts"]["coding"], json!({"dock": {"c": 1}, "hidden": [4], "sizes": {"2": 300}}));
        switch(&kept, data.path(), root, &json!("coding")).expect("switched");
        let v = state(&kept, data.path(), root);
        assert_eq!(v["view_state"]["dock"], json!({"c": 1}));
        assert_eq!(v["view_state"]["editors"], json!(["a.rs", "b.rs"]), "what is open is shared");
        assert!(switch(&kept, data.path(), root, &json!("zen")).is_err(), "no such mode");
        assert_eq!(state(&kept, data.path(), root)["workbench_mode"], "coding");
    }

    #[test]
    fn a_look_kept_before_the_modes_is_the_coding_layout() {
        let data = tempfile::tempdir().expect("data");
        let root = Path::new("/work");
        let file = file_of(data.path(), root);
        std::fs::create_dir_all(file.parent().expect("dir")).expect("dir");
        let old =
            json!({"editors": ["a.rs"], "dock": {"d": 1}, "hidden": [2], "sizes": {"5": 400}, "search": {"q": 1}});
        std::fs::write(&file, old.to_string()).expect("old");
        let v = state(&Kept::default(), data.path(), root);
        assert_eq!((v["workbench_mode"].as_str(), &v["view_state"]), (Some("coding"), &old));
        assert_eq!(v["view_state_problem"], Value::Null);
    }

    #[test]
    fn a_look_that_cannot_be_used_is_moved_aside_and_said_once_kept_again_it_is_not() {
        let data = tempfile::tempdir().expect("data");
        let root = Path::new("/work");
        let file = file_of(data.path(), root);
        std::fs::create_dir_all(file.parent().expect("dir")).expect("dir");
        let big = json!({"draft": "x".repeat(MAX as usize)}).to_string();
        for (text, why) in [("{\"dock\": ", "EOF"), ("[1, 2]", "not a layout"), (big.as_str(), "larger than 1024 KiB")]
        {
            std::fs::write(&file, text).expect("kept");
            let kept = Kept::default();
            let v = state(&kept, data.path(), root);
            assert_eq!(v["view_state"], json!({}), "the defaults");
            let said = v["view_state_problem"].as_str().unwrap_or_default();
            assert!(said.contains(why) && said.contains(".json.bad"), "{said}");
            assert!(!file.exists());
            assert_eq!(std::fs::read_to_string(file.with_extension("json.bad")).expect("aside"), text);
            keep(&kept, data.path(), root, &json!({"draft": "y"})).expect("kept");
            assert_eq!(state(&kept, data.path(), root)["view_state_problem"], Value::Null);
        }
    }

    #[test]
    fn a_look_the_system_cannot_read_is_left_as_it_is_and_not_written_over() {
        let data = tempfile::tempdir().expect("data");
        let root = Path::new("/work");
        let file = file_of(data.path(), root);
        // Not a file the program can read: a folder where it would be. The look moved aside before stays too.
        std::fs::create_dir_all(&file).expect("in the way");
        let bad = file.with_extension("json.bad");
        std::fs::write(&bad, "before").expect("aside");
        let kept = Kept::default();
        let v = state(&kept, data.path(), root);
        assert_eq!(v["view_state"], json!({}), "the defaults");
        let said = v["view_state_problem"].as_str().unwrap_or_default();
        assert!(said.contains("could not be read") && !said.contains(".json.bad"), "{said}");
        assert!(file.is_dir(), "left where it is");
        assert_eq!(std::fs::read_to_string(&bad).expect("aside"), "before");
        // What is kept is held, not written over it; the mode is said not kept.
        keep(&kept, data.path(), root, &json!({"draft": "y"})).expect("held");
        let (_, unkept) = switch(&kept, data.path(), root, &json!("workflow")).expect("chosen");
        assert!(unkept.is_some_and(|e| e.contains("not kept")));
        assert!(file.is_dir());
        let v = state(&kept, data.path(), root);
        assert_eq!((&v["workbench_mode"], &v["view_state"]["draft"]), (&json!("workflow"), &json!("y")));
    }

    #[test]
    fn a_look_too_large_to_keep_is_not_kept_and_the_one_before_stays() {
        let data = tempfile::tempdir().expect("data");
        let (kept, root) = (Kept::default(), Path::new("/work"));
        keep(&kept, data.path(), root, &json!({"draft": "small"})).expect("kept");
        let e = keep(&kept, data.path(), root, &json!({"draft": "x".repeat(MAX as usize)})).expect_err("too large");
        assert!(e.contains("larger than"), "{e}");
        assert_eq!(state(&Kept::default(), data.path(), root)["view_state"], json!({"draft": "small"}));
        assert_eq!(state(&kept, data.path(), root)["view_state"], json!({"draft": "small"}));
    }
}
