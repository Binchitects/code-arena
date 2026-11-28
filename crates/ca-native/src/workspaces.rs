//! The workspace's folders, as VS Code's multi-root workspaces: folders added beside the one worked in (File: Add
//! Folder to Workspace…, the Explorer's button), and `.code-workspace` files (Open Workspace from File…, Save
//! Workspace As…, Close Workspace, Open Workspace Configuration File). What every part has (`register`, `take`) is
//! said in `ext.rs`.
//!
//! Each folder added is a root of its own under the project's files in the Explorer, with × to take it out; its
//! files are named by their whole path everywhere in the window (tabs, Search, Quick Open), and Source Control
//! shows its repository. The session keeps them for the folder worked in and adds them again when it begins; the
//! window learns them from `workspace_file{folders, path, name, missing}` (`ide_folders.rs` in the driver says
//! the messages). With a `.code-workspace` file open the Explorer's title is "<NAME> (WORKSPACE)".

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use serde_json::{Value, json};

use crate::state::{Send, Ui};
use crate::widgets::{dialog, quick, toast};

/// The commands, VS Code's ids.
pub const ADD: &str = "workbench.action.addRootFolder";
pub const REMOVE: &str = "workbench.action.removeRootFolder";
pub const OPEN: &str = "workbench.action.openWorkspace";
pub const SAVE_AS: &str = "workbench.action.saveWorkspaceAs";
pub const CLOSE: &str = "workbench.action.closeFolder";
pub const CONFIG: &str = "workbench.action.openWorkspaceConfigFile";

/// The key the window's own workspace messages are sent with.
const KEY: &str = "workspaces";
/// The key the workspace is asked with on each `state`.
const STATE_KEY: &str = "workspaces_state";

/// A folder added to the workspace: its whole path, and its name.
#[derive(Clone, Debug, PartialEq)]
pub struct Root {
    pub path: String,
    pub name: String,
}

#[derive(Clone, Copy)]
struct Workspaces {
    /// The folders added, in the order added.
    roots: RwSignal<Vec<Root>>,
    /// The `.code-workspace` file open, and its name.
    file: RwSignal<Option<(String, String)>>,
    /// The folder the roots are of: another folder's `state` lets them go.
    folder: RwSignal<String>,
    /// A Save Workspace As waiting for the answer to "replace it?".
    saving: RwSignal<Option<String>>,
}

impl crate::ext::State for Workspaces {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Workspaces {
            roots: s.create_rw_signal(Vec::new()),
            file: s.create_rw_signal(None),
            folder: s.create_rw_signal(String::new()),
            saving: s.create_rw_signal(None),
        }
    }
}

fn state(ui: Ui) -> Workspaces {
    ui.state::<Workspaces>()
}

/// The folders added to the workspace. Followed.
pub fn roots(ui: Ui) -> Vec<Root> {
    state(ui).roots.get()
}

/// The folders added to the workspace, as they are now.
pub fn roots_now(ui: Ui) -> Vec<Root> {
    state(ui).roots.get_untracked()
}

/// The root a path is in (the root itself too): a whole path under a folder added.
pub fn root_in<'a>(roots: &'a [Root], path: &str) -> Option<&'a Root> {
    roots.iter().find(|r| path == r.path || path.strip_prefix(&r.path).is_some_and(|rest| rest.starts_with('/')))
}

/// Whether a path is a folder added to the workspace itself.
pub fn is_root(ui: Ui, path: &str) -> bool {
    state(ui).roots.with_untracked(|r| r.iter().any(|r| r.path == path))
}

/// A path as the person reads it relative: from the top of the root it is in, or from the project's.
pub fn relative(roots: &[Root], path: &str) -> String {
    match root_in(roots, path) {
        Some(r) => path[r.path.len()..].trim_start_matches('/').to_string(),
        None => path.to_string(),
    }
}

/// The Explorer's title, as VS Code's: the workspace file's name with "(Workspace)", else the folder's. Followed.
pub fn title(ui: Ui) -> String {
    match state(ui).file.get() {
        Some((_, name)) => format!("{name} (Workspace)").to_uppercase(),
        None => ui.folder.get().rsplit('/').next().unwrap_or("").to_uppercase(),
    }
}

/// Whether there is a workspace to close or save: a folder added, or a file open.
fn any(ui: Ui) -> bool {
    let st = state(ui);
    st.roots.with_untracked(|r| !r.is_empty()) || st.file.with_untracked(Option::is_some)
}

/// Nothing is changed while an answer is written: said, and true.
fn busy(ui: Ui) -> bool {
    let running = ui.running.get_untracked();
    if running {
        toast::info(ui, "Wait for the answer to end, or stop it, to change the workspace.");
    }
    running
}

/// A folder the Add Folder dialog picked, added.
pub fn add(ui: Ui, send: &Send, path: &str) {
    if !busy(ui) {
        send(json!({"type": "folders_add", "path": path, "key": KEY}));
    }
}

/// A folder added taken out of the workspace (the × on its row, its menu).
pub fn remove(ui: Ui, send: &Send, path: &str) {
    if !busy(ui) {
        send(json!({"type": "folders_remove", "path": path, "key": KEY}));
    }
}

/// A `.code-workspace` file the Open Workspace dialog picked, opened (`open_folder` asked about the tabs with
/// changes and covered the window when its first folder is another).
pub fn open(ui: Ui, send: &Send, path: &str) {
    if !busy(ui) {
        send(json!({"type": "workspace_open", "path": path, "key": KEY}));
    }
}

/// Remove Folder from Workspace…: which, picked from the roots (at once when there is one).
fn pick_remove(ui: Ui, send: &Send) {
    let roots = roots_now(ui);
    let home = crate::open_folder::home_of(ui);
    let items: Vec<quick::Item> = roots
        .iter()
        .map(|r| {
            quick::item(&r.path, &r.name)
                .description(&crate::open_folder::tilde(&r.path, home.as_deref()))
                .icon("root-folder")
        })
        .collect();
    match roots.len() {
        0 => {
            toast::info(ui, "No folder was added to the workspace.");
        }
        1 => remove(ui, send, &roots[0].path),
        _ => {
            let send = send.clone();
            quick::pick("Remove Folder from Workspace").placeholder("Select workspace folder").items(items).open(
                ui,
                move |item| {
                    if let Some(item) = item {
                        remove(ui, &send, &item.id);
                    }
                },
            );
        }
    }
}

/// The name a workspace is first offered under: the file open, else `<folder>/<folder's name>.code-workspace`.
pub fn offered(folder: &str, file: Option<&str>) -> String {
    if let Some(f) = file {
        return f.to_string();
    }
    let name = folder.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("workspace");
    format!("{}/{name}.code-workspace", folder.trim_end_matches('/'))
}

/// Save Workspace As…: the file's whole path typed (its own name offered), then saved.
fn save_as(ui: Ui, send: &Send) {
    if busy(ui) {
        return;
    }
    let file = state(ui).file.get_untracked().map(|(p, _)| p);
    let first = offered(&ui.folder.get_untracked(), file.as_deref());
    let home = crate::open_folder::home_of(ui);
    let send = send.clone();
    quick::pick("Save Workspace As")
        .placeholder("The whole path of the .code-workspace file")
        .items(vec![quick::item(&first, &crate::open_folder::tilde(&first, home.as_deref())).icon("save-as")])
        .free(|typed| {
            crate::open_folder::is_path(typed).then(|| quick::item(typed, &format!("Save as {typed}")).icon("save-as"))
        })
        .open(ui, move |item| {
            if let Some(item) = item {
                save(ui, &send, &item.id, false);
            }
        });
}

fn save(ui: Ui, send: &Send, path: &str, replace: bool) {
    state(ui).saving.set(Some(path.to_string()));
    send(json!({"type": "workspace_save_as", "path": path, "replace": replace, "key": KEY}));
}

/// Close Workspace: the folders added taken out and the file let go of, after VS Code's question.
fn close(ui: Ui, send: &Send) {
    if busy(ui) {
        return;
    }
    if !any(ui) {
        toast::info(ui, "No workspace is open: only the folder is.");
        return;
    }
    let send = send.clone();
    dialog::ask("Do you want to close the workspace?")
        .detail("The folders added to it are taken out of the window; the folder worked in stays.")
        .button("Close Workspace")
        .open(ui, move |a| {
            if a.yes() {
                send(json!({"type": "workspace_close", "key": KEY}));
            }
        });
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add as command_add, command};
    use crate::menus::{FILE, Menu, item};
    command_add(command(ADD, "Workspaces", "Add Folder to Workspace...", crate::open_folder::add_folder));
    command_add(
        command(REMOVE, "Workspaces", "Remove Folder from Workspace...", pick_remove)
            .enabled(|ui| state(ui).roots.with_untracked(|r| !r.is_empty())),
    );
    command_add(command(OPEN, "File", "Open Workspace from File...", crate::open_folder::open_workspace));
    command_add(command(SAVE_AS, "Workspaces", "Save Workspace As...", save_as));
    command_add(command(CLOSE, "Workspaces", "Close Workspace", close).enabled(any));
    command_add(
        command(CONFIG, "Workspaces", "Open Workspace Configuration File", |ui, send| {
            match state(ui).file.get_untracked() {
                Some((path, _)) => ui.open(&path, send),
                None => {
                    toast::info(ui, "No .code-workspace file is open: save the workspace first.");
                }
            }
        })
        .enabled(|ui| state(ui).file.with_untracked(Option::is_some)),
    );
    crate::menus::add(Menu::TitleBar(FILE), item(OPEN).group("1_open").order(15));
    crate::menus::add(Menu::TitleBar(FILE), item(ADD).group("2_workspace").order(10));
    crate::menus::add(Menu::TitleBar(FILE), item(SAVE_AS).group("2_workspace").order(20));
    crate::menus::add(Menu::TitleBar(FILE), item(CLOSE).group("6_close").order(30));
    // The Explorer's own button, and its "…".
    let explorer = Menu::ViewTitle(crate::layout::View::Files);
    crate::menus::add(explorer, item(ADD).title("Add Folder to Workspace").group("navigation").icon("root-folder"));
    crate::menus::add(explorer, item(OPEN).group("9_folder").order(30));
}

/// The roots as the session said them.
pub fn roots_of(m: &Value) -> Vec<Root> {
    m["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let path = f["path"].as_str()?.trim_end_matches('/').to_string();
            let name = f["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string);
            let name = name.unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).to_string());
            Some(Root { path, name })
        })
        .collect()
}

/// The session's messages that are this part's, taken in. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = state(ui);
    match m["type"].as_str().unwrap_or("") {
        // Another folder's roots are not this one's: they go until the session says the new folder's. The first
        // folder's are not let go of (they may have been said before it). Each `state` asks the workspace again.
        "state" => {
            if let Some(f) = m["folder"].as_str()
                && st.folder.with_untracked(|was| was != f)
            {
                let first = st.folder.with_untracked(String::is_empty);
                st.folder.set(f.to_string());
                if !first && st.roots.with_untracked(|r| !r.is_empty()) {
                    st.roots.set(Vec::new());
                }
                if !first && st.file.with_untracked(Option::is_some) {
                    st.file.set(None);
                }
            }
            send(json!({"type": "workspace_file", "key": STATE_KEY}));
        }
        "workspace_file" => {
            let roots = roots_of(m);
            let added: Vec<String> = st
                .roots
                .with_untracked(|was| roots.iter().filter(|r| !was.contains(r)).map(|r| r.path.clone()).collect());
            if st.roots.with_untracked(|r| *r != roots) {
                st.roots.set(roots);
                // Source Control shows the repositories of the folders as they now are.
                crate::scm::repos::ask(ui, send, true);
            }
            let file = m["path"].as_str().map(|p| (p.to_string(), m["name"].as_str().unwrap_or("").to_string()));
            if st.file.with_untracked(|f| *f != file) {
                st.file.set(file);
            }
            for gone in m["missing"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                toast::warning(
                    ui,
                    &format!("The folder {gone} is not there any more: it was left out of the workspace."),
                );
            }
            if m["key"] != KEY {
                return false;
            }
            let saving = st.saving.get_untracked();
            st.saving.set(None);
            match m["error"].as_str() {
                Some("exists") => {
                    let Some(path) = saving else { return false };
                    let send = send.clone();
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    dialog::ask(&format!("'{name}' already exists. Do you want to replace it?"))
                        .kind(dialog::Kind::Warning)
                        .detail("A file with the same name already exists. Replacing it will overwrite its folders.")
                        .button("Replace")
                        .open(ui, move |a| {
                            if a.yes() {
                                save(ui, &send, &path, true);
                            }
                        });
                }
                Some(e) => {
                    toast::error(ui, e);
                }
                // A folder just added is shown open, as VS Code shows it.
                None => {
                    for path in added {
                        if ui.expanded.with_untracked(|e| e.contains(&path)) {
                            send(json!({"type": "ls", "path": path}));
                        } else {
                            ui.toggle_folder(&path, send);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(p: &str) -> Root {
        Root { path: p.into(), name: p.rsplit('/').next().unwrap_or("").into() }
    }

    #[test]
    fn a_path_is_in_the_root_it_begins_with_and_read_from_its_top() {
        let roots = [root("/w/lib"), root("/w/libs")];
        assert_eq!(root_in(&roots, "/w/lib").map(|r| r.path.as_str()), Some("/w/lib"));
        assert_eq!(root_in(&roots, "/w/libs/a.rs").map(|r| r.path.as_str()), Some("/w/libs"));
        assert_eq!(root_in(&roots, "/w/libx/a.rs"), None);
        assert_eq!(root_in(&roots, "src/a.rs"), None);
        assert_eq!(relative(&roots, "/w/lib/src/a.rs"), "src/a.rs");
        assert_eq!(relative(&roots, "src/a.rs"), "src/a.rs");
    }

    #[test]
    fn the_roots_are_taken_from_what_the_session_says_with_their_names() {
        let m =
            json!({"folders": [{"path": "/w/lib/", "name": "Library"}, {"path": "/w/app", "name": ""}, {"name": "x"}]});
        assert_eq!(roots_of(&m), [Root { path: "/w/lib".into(), name: "Library".into() }, root("/w/app")]);
        assert!(roots_of(&json!({})).is_empty());
    }

    #[test]
    fn a_workspace_is_first_offered_under_its_file_or_the_folders_name() {
        assert_eq!(offered("/home/me/proj", None), "/home/me/proj/proj.code-workspace");
        assert_eq!(offered("/home/me/proj", Some("/x/team.code-workspace")), "/x/team.code-workspace");
        assert_eq!(offered("", None), "/workspace.code-workspace");
    }
}
