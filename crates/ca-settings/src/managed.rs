//! The managed settings: an optional file an administrator puts on a computer, which holds what the person using it
//! cannot change. Its values win over the person's file, the project's, a variable and a flag; the settings editor, the
//! terminal's commands and a project's files cannot change them, and say which file holds them.
//!
//! The file is JSON (comments allowed) of the same shape as `settings.json`, with the keys of [`LOCKABLE`] only:
//!
//! - `agent.mode`: the mode every session starts in and keeps.
//! - `permissions`: `allow` (when given) replaces the person's; `deny` is added to theirs and the project's, so no
//!   rule of the person's or a project's can lift what the file denies.
//! - `tools.sandbox`, `tools.sandboxNetwork`, `tools.sandboxHosts`, `tools.sandboxWritable`, `tools.codeSafe`: the
//!   sandbox's settings.
//! - `tools.hideSecrets`: whether secrets in a tool's output are hidden.
//! - `telemetry.otlp`: there at all (`{}`), nobody's numbers are exported; an address in it is not used.
//! - `update.auto`: whether Code Arena puts newer versions in place by itself.
//! - `remote.keepAfterDrop`: how long a session on this host goes on without its window (0: not at all).
//! - `phone.enabled`: whether phones can connect to this computer (`false`: they cannot, whatever the person sets).
//! - `mcp.allowedServers`: the names of the MCP servers that may start (the person's own and a plugin's). The key
//!   being there at all is the list: `[]` allows none. Arena's and Core Intel's own tools are not in it.
//!
//! Where it is: `/etc/code-arena/managed-settings.json` on Linux, `/Library/Application Support/CodeArena/
//! managed-settings.json` on macOS, `%ProgramData%\CodeArena\managed-settings.json` on Windows. A file at that place
//! is the one read; `CODE_ARENA_MANAGED_SETTINGS` names another only while there is none there (for tests, and for a
//! computer that keeps it elsewhere). With no file, nothing is locked and every setting reads as it did before.
//!
//! This is as strong as the file's own permissions: where the person using the computer can write it (or can set the
//! variable while there is no file at the system's place), it is a default they chose to keep, not a lock.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::schema;
use crate::{Env, jsonc};

/// The variable that names a managed file where the system's place has none.
pub const OVERRIDE: &str = "CODE_ARENA_MANAGED_SETTINGS";

/// The file's name at the system's place.
pub const FILE_NAME: &str = "managed-settings.json";

/// The MCP servers that may start, by name: a key of the file that is no setting the person sees.
pub const MCP_ALLOWED: &str = "mcp.allowedServers";

/// What the file may hold.
pub const LOCKABLE: &[&str] = &[
    "agent.mode",
    "permissions",
    "tools.sandbox",
    "tools.sandboxNetwork",
    "tools.sandboxHosts",
    "tools.sandboxWritable",
    "tools.codeSafe",
    "tools.hideSecrets",
    "telemetry.otlp",
    "update.auto",
    "remote.keepAfterDrop",
    "phone.enabled",
    MCP_ALLOWED,
];

/// The file at the system's place for this computer (it may not be there).
pub fn system_path(env: &Env) -> Option<PathBuf> {
    if cfg!(windows) {
        env.get("ProgramData").map(|d| PathBuf::from(d).join("CodeArena").join(FILE_NAME))
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/Application Support/CodeArena").join(FILE_NAME))
    } else {
        Some(PathBuf::from("/etc/code-arena").join(FILE_NAME))
    }
}

/// The file in force: the system's when it is there, else the variable's.
pub fn path(env: &Env) -> Option<PathBuf> {
    system_path(env).filter(|p| p.is_file()).or_else(|| env.get(OVERRIDE).map(PathBuf::from))
}

/// The managed settings, read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Managed {
    pub file: PathBuf,
    values: Map<String, Value>,
}

impl Managed {
    /// Reads the file in force; `None` when there is none. What could not be taken is said in the second list (a
    /// file that does not read gives no lock, and is said so at each start).
    pub fn load(env: &Env) -> (Option<Managed>, Vec<String>) {
        let Some(file) = path(env) else { return (None, vec![]) };
        let Ok(text) = std::fs::read_to_string(&file) else {
            // A variable's file that is not there is no file (the person's computer has none); the system's place
            // was checked to be there already, so this one was said by its being unreadable.
            let said = if file.exists() {
                vec![format!(
                    "The managed settings file {} could not be read: nothing in it is applied.",
                    file.display()
                )]
            } else {
                vec![]
            };
            return (None, said);
        };
        Self::parse(&file, &text)
    }

    /// The file's text, taken as [`Managed::load`] takes it.
    pub fn parse(file: &Path, text: &str) -> (Option<Managed>, Vec<String>) {
        let mut said = Vec::new();
        let shown = file.display();
        let map = match jsonc::parse(text) {
            Ok(Value::Object(m)) => m,
            Ok(_) => {
                said.push(format!("The managed settings file {shown} is not a JSON object: nothing in it is applied."));
                return (None, said);
            }
            Err(e) => {
                said.push(format!("The managed settings file {shown} does not read ({e}): nothing in it is applied."));
                return (None, said);
            }
        };
        let mut flat = Vec::new();
        crate::settings::flatten(map, "", &mut flat);
        let mut values = Map::new();
        for (key, value) in flat {
            if !LOCKABLE.contains(&key.as_str()) {
                said.push(format!(
                    "The managed settings file {shown}: {key} cannot be locked (it may hold {}).",
                    LOCKABLE.join(", ")
                ));
                continue;
            }
            let refusal = if key == MCP_ALLOWED {
                (!value.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                    .then(|| format!("\"{key}\" is a list of server names."))
            } else {
                schema::find(&key).and_then(|s| s.refuses(&value))
            };
            if let Some(why) = refusal {
                said.push(format!("The managed settings file {shown}: {why} It is not applied."));
                continue;
            }
            values.insert(key, value);
        }
        (Some(Managed { file: file.to_path_buf(), values }), said)
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Whether the file locks this setting.
    pub fn locks(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    /// The keys it locks.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.values.keys().map(String::as_str)
    }

    /// Why a setting cannot be changed, in the words said to the person; `None` when it is not locked.
    pub fn why_locked(&self, key: &str) -> Option<String> {
        self.locks(key).then(|| {
            format!(
                "{key} is locked by the managed settings file {}: it can be changed only there, by whoever manages this computer.",
                self.file.display()
            )
        })
    }

    /// The MCP servers that may start; `None` when the file says nothing of it (every one may).
    pub fn mcp_allowed(&self) -> Option<Vec<String>> {
        let list = self.values.get(MCP_ALLOWED)?.as_array()?;
        Some(list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
    }

    /// A setting's value as the file locks it, over what the layers below it gave (`under`): permissions keep every
    /// deny of theirs and take the file's allow when it gives one; any other is the file's.
    pub fn over(&self, key: &str, under: &Value) -> Option<Value> {
        let mine = self.values.get(key)?;
        if key != schema::PERMISSIONS.key {
            return Some(mine.clone());
        }
        let list = |v: &Value, name: &str| -> Vec<Value> {
            v.get(name).and_then(Value::as_array).cloned().unwrap_or_default()
        };
        let mut deny = list(mine, "deny");
        for d in list(under, "deny") {
            if !deny.contains(&d) {
                deny.push(d);
            }
        }
        let allow = if mine.get("allow").is_some() { list(mine, "allow") } else { list(under, "allow") };
        Some(serde_json::json!({"allow": allow, "deny": deny}))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn managed(text: &str) -> Managed {
        let (m, said) = Managed::parse(Path::new("/etc/code-arena/managed-settings.json"), text);
        assert!(said.is_empty(), "{said:?}");
        m.expect("read")
    }

    #[test]
    fn a_key_that_cannot_be_locked_or_a_value_of_the_wrong_kind_is_said_and_left_out() {
        let (m, said) = Managed::parse(
            Path::new("/m.json"),
            r#"{"agent.model": "x", "agent.mode": "plan", "tools.sandbox": "maybe", "mcp.allowedServers": [1]}"#,
        );
        let m = m.expect("read");
        assert_eq!(m.keys().collect::<Vec<_>>(), vec!["agent.mode"]);
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said.iter().any(|s| s.contains("agent.model cannot be locked")));
    }

    #[test]
    fn a_file_that_does_not_read_locks_nothing_and_says_so() {
        let (m, said) = Managed::parse(Path::new("/m.json"), "{ nope");
        assert!(m.is_none());
        assert!(said[0].contains("/m.json") && said[0].contains("nothing in it is applied"), "{said:?}");
    }

    #[test]
    fn the_reason_names_the_setting_and_the_file() {
        let m = managed(r#"{"agent.mode": "plan"}"#);
        let why = m.why_locked("agent.mode").expect("locked");
        assert!(why.contains("agent.mode") && why.contains("/etc/code-arena/managed-settings.json"), "{why}");
        assert!(m.why_locked("agent.model").is_none());
    }

    #[test]
    fn permissions_keep_every_deny_and_take_the_files_allow() {
        let m = managed(r#"{"permissions": {"allow": ["read_file"], "deny": ["run_shell(rm *)"]}}"#);
        let under = json!({"allow": ["run_shell"], "deny": ["read_file(.env*)"]});
        assert_eq!(
            m.over("permissions", &under),
            Some(json!({"allow": ["read_file"], "deny": ["run_shell(rm *)", "read_file(.env*)"]}))
        );
        let deny_only = managed(r#"{"permissions": {"deny": ["run_shell(rm *)"]}}"#);
        assert_eq!(
            deny_only.over("permissions", &under),
            Some(json!({"allow": ["run_shell"], "deny": ["run_shell(rm *)", "read_file(.env*)"]}))
        );
    }

    #[test]
    fn an_empty_allow_list_of_servers_allows_none_and_no_key_allows_all() {
        assert_eq!(managed(r#"{"mcp.allowedServers": []}"#).mcp_allowed(), Some(vec![]));
        assert_eq!(managed(r#"{"agent.mode": "ask"}"#).mcp_allowed(), None);
    }
}
