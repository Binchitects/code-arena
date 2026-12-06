//! The folder the IDE is opened on: another one opened in the same window (File: Open Folder…), and the folders
//! opened before (Open Recent…).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `folder_open{path, key?}`: between turns only (refused while one runs). A new session is begun in the folder
//!   (`~/` the home folder's), the one left kept in the store; the project's side is made again when its root is
//!   another. The driver then sends `state` (with the folder's own `view_state`) and `tasks` itself. Always
//!   answered by `folder_opened{path, key, folder?, error?}`: `folder` the folder now worked in, `error` why
//!   nothing changed (not a folder, already open, not prepared).
//! - `recent_folders{key?}` -> `recent_folders{key, home, items: [{path, workspace}]}`: the folders opened, the latest
//!   first, those not there any more left out; answered while a turn runs too. `workspace` is always false (a
//!   workspace of several folders is not opened yet).
//! - `recent_clear{key?}`: Clear Recently Opened; the folder worked in stays. Answered by `recent_folders`.
//!
//! The list is kept in `recent-folders.json` in the data folder; the folder worked in is put first at the start
//! and on each folder opened.
//!
//! # The workspace's folders
//!
//! Folders added beside the one worked in (File: Add Folder to Workspace…) are its own roots: the window names
//! their files by whole path, Search and Quick Open look through them, Source Control finds their repositories,
//! and the agent's tools may use them (`ca_workspace::Workspace::add_folder`). They are kept for the folder worked
//! in (`workspace-folders.json` in the data folder) and added again whenever its session begins; one that is not
//! there any more is left out and said. A `.code-workspace` file, as VS Code's, keeps them too: its `folders`
//! (`{path, name?}`, a path from the file's own folder), the first the folder worked in, and its `settings`.
//!
//! - `folders_add{path, key?}`, `folders_remove{path, key?}`: between turns only. A folder added once, never the
//!   project or one inside it. When a `.code-workspace` file is open its `folders` are written again (the rest
//!   of its text, its comments, kept).
//! - `workspace_open{path, key?}`: between turns only. Its first folder there is the one worked in (opened as
//!   `folder_open` opens one, when it is another), the rest added.
//! - `workspace_save_as{path, replace?, key?}`: between turns only. The folders written to the file named (a
//!   `.code-workspace` name given when it has none); one there already is written over only with `replace`
//!   (else `error: "exists"`), its other keys and comments kept. The file is then the workspace's.
//! - `workspace_close{key?}`: between turns only. The added folders taken out, the file let go of.
//! - `workspace_file{key?}`, answered while a turn runs too.
//!
//! Each is answered by `workspace_file{key, path, name, folders: [{path, name}], settings, missing, error?}`:
//! the file open (`path`, `name` its own name without `.code-workspace`; both null when none is), the folders
//! added (whole paths as the window names their files, each with its name), the file's `settings`, and the
//! folders left out as not there. It is sent by itself too (with no key) when a session begins with folders left
//! out.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use std::sync::Arc;

use ca_workspace::Workspace;

use crate::ide_ext::{Area, Ctx, Rule, Shared, kind, send};
use crate::ide_files::person_path;
use crate::session::Resume;

/// The file the folders are kept in: `{"folders": ["/abs/path", …]}`.
const FILE: &str = "recent-folders.json";

/// The most folders kept.
const MOST: usize = 50;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("folder_open", Rule::Refuse("open another folder")),
        ("recent_folders", Rule::Turn),
        ("recent_clear", Rule::Turn),
        ("folders_add", Rule::Refuse("add a folder to the workspace")),
        ("folders_remove", Rule::Refuse("remove a folder from the workspace")),
        ("workspace_open", Rule::Refuse("open a workspace")),
        ("workspace_save_as", Rule::Refuse("save the workspace")),
        ("workspace_close", Rule::Refuse("close the workspace")),
        ("workspace_file", Rule::Turn),
    ];

    /// The folder worked in, put first in the list (at the start, and once more for each folder opened). The
    /// folders kept for it are added again at once (a small file read), so that no path of theirs a face asks for
    /// next is refused; the faces ask `workspace_file` with each `state`, and are told only of the folders left out.
    fn start(sh: &Shared) {
        let (data, folder) = (sh.paths.data.clone(), sh.folder.clone());
        let both = [sh.workspace.clone(), sh.side.workspace().clone()];
        let missing = restore(&both, &data, &folder);
        if !missing.is_empty() {
            send(&sh.out, told(&both[0], &kept_of(&data, &folder), &Value::Null, &missing, None));
        }
        tokio::task::spawn_blocking(move || {
            let list = pushed(read(&data), &folder);
            let _ = write(&data, &list);
        });
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        if kind(m) == "workspace_file" {
            let (data, folder, out, key) = (sh.paths.data.clone(), sh.folder.clone(), sh.out.clone(), m["key"].clone());
            let ws = sh.workspace.clone();
            tokio::task::spawn_blocking(move || send(&out, told(&ws, &kept_of(&data, &folder), &key, &[], None)));
            return true;
        }
        let clear = match kind(m) {
            "recent_folders" => false,
            "recent_clear" => true,
            _ => return false,
        };
        let (data, folder, out, key) = (sh.paths.data.clone(), sh.folder.clone(), sh.out.clone(), m["key"].clone());
        let home = sh.home.as_ref().map(|h| h.display().to_string());
        tokio::task::spawn_blocking(move || {
            if clear {
                let _ = write(&data, std::slice::from_ref(&folder));
            }
            let items: Vec<Value> = read(&data)
                .into_iter()
                .filter(|f| Path::new(f).is_dir())
                .map(|f| json!({"path": f, "workspace": false}))
                .collect();
            send(&out, json!({"type": "recent_folders", "key": key, "items": items, "home": home}));
        });
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        if matches!(
            kind(m),
            "folders_add" | "folders_remove" | "workspace_open" | "workspace_save_as" | "workspace_close"
        ) {
            let reply = workspace_idle(ctx, m).await;
            send(&ctx.drv.out, reply);
            return true;
        }
        if kind(m) != "folder_open" {
            return false;
        }
        let path = m["path"].as_str().unwrap_or("");
        let mut reply = json!({"type": "folder_opened", "path": path, "key": m["key"]});
        match open(ctx, path).await {
            Ok(folder) => reply["folder"] = json!(folder),
            Err(e) => reply["error"] = json!(e),
        }
        send(&ctx.drv.out, reply);
        true
    }
}

/// Another folder worked in: a new session begun there. The folder now worked in, or why nothing changed.
async fn open(ctx: &mut Ctx<'_>, path: &str) -> Result<String, String> {
    let dir = folder_of(path, ctx.sh.home.as_deref())?;
    if dir == ctx.p.agent.ctx.workspace.cwd() {
        return Err(format!("{} is open already.", person_path(&dir)));
    }
    // The window lets its terminals go: their shells end, and another side takes the old one's place, so a new
    // shell begins in the folder opened even when it is under the same root.
    let side = ctx.side.clone();
    crate::ide_sessions::switch_in(ctx, Resume::New, Some(dir)).await?;
    side.close_terminals();
    Ok(ctx.p.folder.clone())
}

/// The file the workspaces' folders are kept in: `{"<folder worked in>": {folders, file?}, …}`.
const WORKSPACES: &str = "workspace-folders.json";

/// What is kept for a folder worked in: the folders added beside it, and the `.code-workspace` file open.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Kept {
    #[serde(default)]
    folders: Vec<Folder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
}

/// A folder of the workspace: its whole real path, and the name a `.code-workspace` file gave it. The path is the one
/// the workspace has (`\\?\C:\…` on Windows), so that it is compared with the workspace's folders and the folder
/// worked in as it is; what the person reads, and the `.code-workspace` file, name it as [`person_path`] does.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Folder {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

impl Folder {
    fn of(path: &Path, name: Option<String>) -> Folder {
        Folder { path: path.to_string_lossy().into_owned(), name }
    }

    /// The name shown: the one given, else its last folder's.
    fn shown(&self) -> String {
        self.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
            Path::new(&self.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(self.path.clone())
        })
    }
}

fn read_kept(data: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(data.join(WORKSPACES))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// What is kept for a folder worked in (nothing when none is).
fn kept_of(data: &Path, folder: &str) -> Kept {
    read_kept(data).get(folder).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

/// What is kept for a folder worked in, written whole (taken out when it holds nothing).
fn keep(data: &Path, folder: &str, kept: &Kept) -> std::io::Result<()> {
    let mut all = read_kept(data);
    if *kept == Kept::default() {
        all.remove(folder);
    } else {
        all.insert(folder.to_string(), serde_json::to_value(kept)?);
    }
    std::fs::create_dir_all(data)?;
    let tmp = data.join(format!("{WORKSPACES}.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&Value::Object(all))?)?;
    std::fs::rename(tmp, data.join(WORKSPACES))
}

/// The folders kept for a folder worked in, added to its workspaces (the agent's and the window's): a file's own
/// folders when one is open and still read. The folders not there any more are left out, and given back.
fn restore(both: &[Arc<Workspace>; 2], data: &Path, folder: &str) -> Vec<String> {
    let mut kept = kept_of(data, folder);
    let file = kept.file.as_ref().map(PathBuf::from);
    if let Some(f) = &file
        && let Ok(text) = std::fs::read_to_string(f)
        && let Ok(listed) = folders_in(&text, f.parent().unwrap_or(Path::new("/")))
    {
        kept.folders = listed.into_iter().filter(|d| d.path != folder).collect();
    }
    let mut missing = Vec::new();
    for ws in both {
        ws.set_file(file.clone().filter(|f| f.is_file()));
        for f in &kept.folders {
            if ws.add_folder(Path::new(&f.path)).is_err() && !missing.contains(&f.path) {
                missing.push(f.path.clone());
            }
        }
    }
    missing
}

/// The `folders` of a `.code-workspace` file's text, each path made whole from the file's folder (links
/// resolved when it is there); why the text is not a workspace.
fn folders_in(text: &str, dir: &Path) -> Result<Vec<Folder>, String> {
    let v = ca_settings::jsonc::parse(text).map_err(|e| format!("it is not JSON: {e}"))?;
    let list = v["folders"].as_array().ok_or("it has no folders")?;
    Ok(list
        .iter()
        .filter_map(|f| {
            let given = f["path"].as_str().or_else(|| f["uri"].as_str()?.strip_prefix("file://"))?;
            let whole = if Path::new(given).is_absolute() { PathBuf::from(given) } else { dir.join(given) };
            let real = std::fs::canonicalize(&whole).unwrap_or(whole);
            Some(Folder::of(&real, f["name"].as_str().map(str::to_string)))
        })
        .collect())
}

/// A folder as a `.code-workspace` file names it: from the file's own folder when it is inside it, else whole, as
/// the person reads it (`C:\Users\…` on Windows, not the `\\?\C:\Users\…` a real path is kept as).
fn relative(dir: &Path, to: &Path) -> String {
    match to.strip_prefix(dir) {
        Ok(r) if r.as_os_str().is_empty() => ".".into(),
        Ok(r) => r.to_string_lossy().replace('\\', "/"),
        Err(_) => person_path(to),
    }
}

/// A `.code-workspace` file's text with these folders in it: a new file's, or the one there with only its
/// `folders` written again (its settings, its comments kept).
fn file_text(old: Option<&str>, dir: &Path, folders: &[Folder]) -> Result<String, String> {
    let list: Vec<Value> = folders
        .iter()
        .map(|f| {
            let mut v = json!({"path": relative(dir, Path::new(&f.path))});
            if let Some(n) = &f.name {
                v["name"] = json!(n);
            }
            v
        })
        .collect();
    match old.filter(|t| !t.trim().is_empty()) {
        Some(text) => ca_settings::settings::edited(text, None, "folders", Some(&Value::Array(list))),
        None => {
            let v = json!({"folders": list, "settings": {}});
            Ok(format!("{}\n", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?))
        }
    }
}

/// The workspace as the window shows it (`workspace_file`).
fn told(ws: &Workspace, kept: &Kept, key: &Value, missing: &[String], error: Option<String>) -> Value {
    let named = |p: &Path| kept.folders.iter().find(|f| Path::new(&f.path) == p).and_then(|f| f.name.clone());
    let folders: Vec<Value> = ws
        .folders()
        .iter()
        .map(|p| {
            let f = Folder::of(p, named(p));
            json!({"path": crate::ide_files::page_path(p), "name": f.shown()})
        })
        .collect();
    let file = ws.file();
    let name = file.as_ref().and_then(|f| f.file_name()).map(|n| {
        let n = n.to_string_lossy();
        n.strip_suffix(".code-workspace").unwrap_or(&n).to_string()
    });
    let settings = file
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| ca_settings::jsonc::parse(&t).ok())
        .map(|v| v["settings"].clone())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let missing: Vec<String> = missing.iter().map(|m| person_path(Path::new(m))).collect();
    let mut v = json!({"type": "workspace_file", "key": key, "path": file.map(|f| person_path(&f)),
        "name": name, "folders": folders, "settings": settings, "missing": missing});
    if let Some(e) = error {
        v["error"] = json!(e);
    }
    v
}

/// One of the workspace's messages between turns, answered with the workspace as it now is.
async fn workspace_idle(ctx: &mut Ctx<'_>, m: &Value) -> Value {
    let data = ctx.sh.paths.data.clone();
    let mut missing = Vec::new();
    let done = match kind(m) {
        "folders_add" => add(ctx, &data, m["path"].as_str().unwrap_or("")),
        "folders_remove" => remove(ctx, &data, m["path"].as_str().unwrap_or("")),
        "workspace_close" => close(ctx, &data),
        "workspace_save_as" => save_as(ctx, &data, m["path"].as_str().unwrap_or(""), m["replace"] == true),
        _ => match open_file(ctx, &data, m["path"].as_str().unwrap_or("")).await {
            Ok(left_out) => {
                missing = left_out;
                Ok(())
            }
            Err(e) => Err(e),
        },
    };
    let ws = ctx.p.agent.ctx.workspace.clone();
    told(&ws, &kept_of(&data, &ctx.p.folder), &m["key"], &missing, done.err())
}

/// The agent's workspace and the window's: a folder is added to, or taken out of, both.
fn both(ctx: &Ctx<'_>) -> [Arc<Workspace>; 2] {
    [ctx.p.agent.ctx.workspace.clone(), ctx.side.workspace().clone()]
}

/// The folders added, kept, and written to the `.code-workspace` file when one is open.
fn kept_now(ctx: &Ctx<'_>, data: &Path, mut kept: Kept) -> Result<(), String> {
    let ws = &ctx.p.agent.ctx.workspace;
    let names: Vec<Folder> = std::mem::take(&mut kept.folders);
    kept.folders = ws
        .folders()
        .iter()
        .map(|p| Folder::of(p, names.iter().find(|f| Path::new(&f.path) == p).and_then(|f| f.name.clone())))
        .collect();
    kept.file = ws.file().map(|f| f.to_string_lossy().into_owned());
    if let Some(file) = ws.file() {
        let dir = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        let mut all = vec![Folder::of(ws.cwd(), None)];
        all.extend(kept.folders.iter().cloned());
        let old = std::fs::read_to_string(&file).ok();
        let text = file_text(old.as_deref(), &dir, &all)?;
        std::fs::write(&file, text).map_err(|e| format!("{} could not be written: {e}", person_path(&file)))?;
    }
    keep(data, &ctx.p.folder, &kept).map_err(|e| format!("The workspace's folders could not be kept: {e}"))
}

fn add(ctx: &mut Ctx<'_>, data: &Path, path: &str) -> Result<(), String> {
    let dir = folder_of(path, ctx.sh.home.as_deref())?;
    let ws = ctx.p.agent.ctx.workspace.clone();
    if dir.starts_with(ws.root()) {
        return Err(format!("{} is in the project already.", person_path(&dir)));
    }
    if ws.folders().contains(&dir) {
        return Err(format!("{} is in the workspace already.", person_path(&dir)));
    }
    for w in both(ctx) {
        w.add_folder(&dir).map_err(|e| format!("{} cannot be added: {e}", person_path(&dir)))?;
    }
    kept_now(ctx, data, kept_of(data, &ctx.p.folder))
}

fn remove(ctx: &mut Ctx<'_>, data: &Path, path: &str) -> Result<(), String> {
    let mut any = false;
    for w in both(ctx) {
        if let Some(dir) = added_named(&w, path) {
            any |= w.remove_folder(&dir);
        }
    }
    if !any {
        return Err(format!("{path} is not a folder of the workspace."));
    }
    kept_now(ctx, data, kept_of(data, &ctx.p.folder))
}

/// The folder added to the workspace a face names: as the page names it (`C:/…` on Windows), or whole as it is kept.
fn added_named(ws: &Workspace, path: &str) -> Option<PathBuf> {
    let path = path.trim_end_matches('/');
    ws.folders()
        .into_iter()
        .find(|f| f.as_os_str() == path || crate::ide_files::page_path(f).trim_end_matches('/') == path)
}

fn close(ctx: &mut Ctx<'_>, data: &Path) -> Result<(), String> {
    for w in both(ctx) {
        for f in w.folders() {
            w.remove_folder(&f);
        }
        w.set_file(None);
    }
    keep(data, &ctx.p.folder, &Kept::default()).map_err(|e| format!("The workspace could not be closed: {e}"))
}

/// The file a typed name for a workspace names: whole, with `.code-workspace` at its end.
fn workspace_path(path: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("Which file to save the workspace in?".into());
    }
    let mut whole = crate::ide_chat::mentions::whole(path.trim(), home);
    if !whole.is_absolute() {
        return Err(format!("{path} is not a whole path."));
    }
    if whole.extension().is_none_or(|e| e != "code-workspace") {
        let name = format!("{}.code-workspace", whole.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
        whole.set_file_name(name);
    }
    Ok(whole)
}

fn save_as(ctx: &mut Ctx<'_>, data: &Path, path: &str, replace: bool) -> Result<(), String> {
    let file = workspace_path(path, ctx.sh.home.as_deref())?;
    if file.is_dir() {
        return Err(format!("{} is a folder.", file.display()));
    }
    // Its folder's real path, as the workspace keeps the file open (a name typed `C:\…` is that file on Windows).
    let real = |file: &Path| {
        file.parent()
            .and_then(|d| std::fs::canonicalize(d).ok())
            .map_or(file.to_path_buf(), |d| d.join(file.file_name().unwrap_or_default()))
    };
    if file.exists() && !replace && ctx.p.agent.ctx.workspace.file() != Some(real(&file)) {
        return Err("exists".into());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} cannot be made: {e}", dir.display()))?;
    }
    let file = real(&file);
    for w in both(ctx) {
        w.set_file(Some(file.clone()));
    }
    kept_now(ctx, data, kept_of(data, &ctx.p.folder))
}

/// A `.code-workspace` file opened: its first folder there worked in, the rest added. The folders left out.
async fn open_file(ctx: &mut Ctx<'_>, data: &Path, path: &str) -> Result<Vec<String>, String> {
    let whole = crate::ide_chat::mentions::whole(path.trim(), ctx.sh.home.as_deref());
    let file = std::fs::canonicalize(&whole).map_err(|e| format!("{} cannot be opened: {e}", whole.display()))?;
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{} cannot be read: {e}", person_path(&file)))?;
    let listed = folders_in(&text, file.parent().unwrap_or(Path::new("/")))
        .map_err(|e| format!("{} is not a workspace: {e}", person_path(&file)))?;
    let (there, missing): (Vec<Folder>, Vec<Folder>) = listed.into_iter().partition(|f| Path::new(&f.path).is_dir());
    let missing: Vec<String> = missing.into_iter().map(|f| f.path).collect();
    let Some(first) = there.first().cloned() else {
        return Err(format!("None of the folders of {} is there.", person_path(&file)));
    };
    let kept = Kept {
        folders: there[1..].iter().filter(|f| !Path::new(&f.path).starts_with(&first.path)).cloned().collect(),
        file: Some(file.to_string_lossy().into_owned()),
    };
    // Kept first: when the folder is another, its session's beginning adds them (`Area::start`).
    keep(data, &first.path, &kept).map_err(|e| format!("The workspace's folders could not be kept: {e}"))?;
    if Path::new(&first.path) != ctx.p.agent.ctx.workspace.cwd() {
        open(ctx, &first.path).await?;
        return Ok(missing);
    }
    for w in both(ctx) {
        for f in w.folders() {
            w.remove_folder(&f);
        }
    }
    let _ = restore(&both(ctx), data, &first.path);
    Ok(missing)
}

/// The folder a typed path names, made whole and without links; why it cannot be opened.
fn folder_of(path: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("Which folder to open?".into());
    }
    let whole = crate::ide_chat::mentions::whole(path.trim(), home);
    if !whole.is_absolute() {
        return Err(format!("{path} is not a whole path."));
    }
    match std::fs::canonicalize(&whole) {
        Ok(dir) if dir.is_dir() => Ok(dir),
        Ok(_) => Err(format!("{} is not a folder.", whole.display())),
        Err(e) => Err(format!("{} cannot be opened: {e}", whole.display())),
    }
}

/// The folders kept, the latest first; none when the file is not there or not read.
pub(crate) fn read(data: &Path) -> Vec<String> {
    std::fs::read_to_string(data.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["folders"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|f| f.as_str().map(str::to_string))
        .collect()
}

/// The list with a folder put first: once, `MOST` at most.
fn pushed(mut list: Vec<String>, folder: &str) -> Vec<String> {
    if folder.is_empty() {
        return list;
    }
    list.retain(|f| f != folder);
    list.insert(0, folder.to_string());
    list.truncate(MOST);
    list
}

/// The list kept, written whole so that a reader never finds half a file.
fn write(data: &Path, list: &[String]) -> std::io::Result<()> {
    std::fs::create_dir_all(data)?;
    let tmp = data.join(format!("{FILE}.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&json!({"folders": list}))?)?;
    std::fs::rename(tmp, data.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_opened_again_goes_first_once_and_the_list_is_cut() {
        let list = pushed(vec!["/a".into(), "/b".into(), "/c".into()], "/b");
        assert_eq!(list, ["/b", "/a", "/c"]);
        let long: Vec<String> = (0..MOST).map(|i| format!("/{i}")).collect();
        let list = pushed(long, "/new");
        assert_eq!((list.len(), list[0].as_str(), list.last().map(String::as_str)), (MOST, "/new", Some("/48")));
        assert_eq!(pushed(vec!["/a".into()], ""), ["/a"]);
    }

    #[test]
    fn the_list_is_kept_and_read_back_and_a_missing_file_reads_as_none() {
        let data = tempfile::tempdir().expect("ok");
        assert!(read(data.path()).is_empty());
        write(data.path(), &["/x".into(), "/y".into()]).expect("ok");
        assert_eq!(read(data.path()), ["/x", "/y"]);
    }

    #[test]
    fn a_workspace_file_names_its_folders_from_its_own_folder_and_keeps_its_comments_when_written() {
        let d = tempfile::tempdir().expect("ok");
        let top = std::fs::canonicalize(d.path()).expect("ok");
        std::fs::create_dir_all(top.join("app")).expect("ok");
        std::fs::create_dir_all(top.join("lib")).expect("ok");
        let text = "{\n  // mine\n  \"folders\": [{\"path\": \"app\"}, {\"path\": \"./lib\", \"name\": \"Library\"}, {\"path\": \"gone\"},],\n  \"settings\": {\"editor.tabSize\": 2}\n}\n";
        let found = folders_in(text, &top).expect("ok");
        let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
        let whole = |n: &str| top.join(n).to_string_lossy().into_owned();
        assert_eq!(paths, [whole("app"), whole("lib"), whole("gone")]);
        assert_eq!((found[0].shown(), found[1].shown()), ("app".to_string(), "Library".to_string()));
        assert!(folders_in("{}", &top).is_err());
        assert!(folders_in("not json", &top).is_err());
        // Written again: only the folders change, from the file's own folder; another folder stays whole.
        let again =
            file_text(Some(text), &top, &[found[0].clone(), Folder::of(Path::new("/elsewhere"), None)]).expect("ok");
        assert!(again.contains("// mine") && again.contains("editor.tabSize"), "{again}");
        let v = ca_settings::jsonc::parse(&again).expect("ok");
        assert_eq!(v["folders"], json!([{"path": "app"}, {"path": "/elsewhere"}]));
        let new = file_text(None, &top, &[Folder::of(&top, None), found[1].clone()]).expect("ok");
        assert_eq!(
            serde_json::from_str::<Value>(&new).expect("ok"),
            json!({"folders": [{"path": "."}, {"path": "lib", "name": "Library"}], "settings": {}})
        );
    }

    /// A folder outside the file's own is written whole as the person names it (`C:\…` on Windows, not `\\?\C:\…`),
    /// and read back as the same folder; the window is told the file and the folders left out so too.
    #[test]
    fn a_folder_elsewhere_is_written_and_told_as_the_person_names_it() {
        let (d, other) = (tempfile::tempdir().expect("ok"), tempfile::tempdir().expect("ok"));
        let top = std::fs::canonicalize(d.path()).expect("ok");
        std::fs::create_dir(other.path().join("lib")).expect("ok");
        let lib = std::fs::canonicalize(other.path().join("lib")).expect("ok");
        let text = file_text(None, &top, &[Folder::of(&top, None), Folder::of(&lib, None)]).expect("ok");
        let v = ca_settings::jsonc::parse(&text).expect("ok");
        let written = v["folders"][1]["path"].as_str().expect("whole").to_string();
        assert_eq!(written, person_path(&lib));
        #[cfg(windows)]
        assert!(written.as_bytes()[1] == b':', "{written}");
        let found = folders_in(&text, &top).expect("ok");
        assert_eq!(found[1].path, lib.to_string_lossy(), "the same folder, as the workspace has it");
        let ws = Workspace::open(&top, &[]).expect("ws");
        ws.add_folder(&lib).expect("added");
        let file = top.join("w.code-workspace");
        ws.set_file(Some(file.clone()));
        let gone = lib.join("gone");
        let t = told(&ws, &Kept::default(), &Value::Null, &[gone.to_string_lossy().into_owned()], None);
        assert_eq!(
            (t["path"].as_str(), t["missing"][0].as_str()),
            (Some(person_path(&file).as_str()), Some(person_path(&gone).as_str()))
        );
    }

    #[test]
    fn the_folders_kept_for_a_folder_come_back_and_one_gone_is_left_out() {
        let d = tempfile::tempdir().expect("ok");
        let (data, project, lib) = (d.path().join("data"), d.path().join("p"), d.path().join("lib"));
        std::fs::create_dir_all(&project).expect("ok");
        std::fs::create_dir_all(&lib).expect("ok");
        let lib = std::fs::canonicalize(lib).expect("ok");
        let kept = Kept {
            folders: vec![Folder::of(&lib, Some("Library".into())), Folder::of(&d.path().join("gone"), None)],
            file: None,
        };
        keep(&data, "/p", &kept).expect("ok");
        assert_eq!(kept_of(&data, "/p"), kept);
        assert_eq!(kept_of(&data, "/other"), Kept::default());
        let ws = Arc::new(Workspace::open(&project, &[]).expect("ok"));
        let other = Arc::new(ws.widened(&project).expect("ok"));
        let missing = restore(&[ws.clone(), other], &data, "/p");
        assert_eq!(missing, [d.path().join("gone").to_string_lossy().into_owned()]);
        assert_eq!(ws.folders(), std::slice::from_ref(&lib));
        let v = told(&ws, &kept, &json!("k"), &missing, None);
        // Named as the page names it, and found again by that name (or whole, as it is kept) to be taken out.
        let page = crate::ide_files::page_path(&lib);
        assert_eq!(v["folders"], json!([{"path": page, "name": "Library"}]));
        assert_eq!(added_named(&ws, &page), Some(lib.clone()));
        assert_eq!(added_named(&ws, &format!("{page}/")), Some(lib.clone()));
        assert_eq!(added_named(&ws, &lib.to_string_lossy()), Some(lib.clone()));
        assert_eq!(added_named(&ws, &d.path().join("gone").to_string_lossy()), None);
        assert_eq!(
            (v["key"].as_str(), v["path"].is_null(), v["missing"].as_array().map(Vec::len)),
            (Some("k"), true, Some(1))
        );
        keep(&data, "/p", &Kept::default()).expect("ok");
        assert!(read_kept(&data).is_empty(), "a folder with nothing kept is taken out");
    }

    #[test]
    fn a_workspace_is_saved_in_a_whole_path_with_its_own_ending() {
        // A whole path as the system writes one: Windows' begin with a drive.
        let whole = |p: &str| PathBuf::from(if cfg!(windows) { format!("C:{p}") } else { p.to_string() });
        let home = whole("/home/me");
        assert_eq!(workspace_path("~/w/team", Some(&home)).expect("ok"), whole("/home/me/w/team.code-workspace"));
        let named = whole("/x/a.code-workspace");
        assert_eq!(workspace_path(&named.to_string_lossy(), None).expect("ok"), named);
        assert!(workspace_path("rel", None).is_err());
        assert!(workspace_path(" ", None).is_err());
    }

    #[test]
    fn only_a_whole_path_to_a_folder_can_be_opened() {
        let home = tempfile::tempdir().expect("ok");
        std::fs::create_dir(home.path().join("proj")).expect("ok");
        std::fs::write(home.path().join("a.txt"), "x").expect("ok");
        let found = folder_of("~/proj", Some(home.path())).expect("ok");
        assert_eq!(found, std::fs::canonicalize(home.path().join("proj")).expect("ok"));
        assert!(folder_of("~/a.txt", Some(home.path())).expect_err("refused").contains("is not a folder"));
        assert!(folder_of("proj", Some(home.path())).expect_err("refused").contains("not a whole path"));
        assert!(folder_of("~/gone", Some(home.path())).expect_err("refused").contains("cannot be opened"));
        assert_eq!(folder_of("  ", None).expect_err("refused"), "Which folder to open?");
    }
}
