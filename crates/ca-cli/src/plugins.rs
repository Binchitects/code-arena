//! Plugins: a folder (or a git repository) bundling commands, sub-agents, skills, hooks and MCP servers, in the common
//! layout (`.code-arena-plugin/plugin.json`, `commands/`, `agents/`, `skills/`, `hooks/hooks.json`, `.mcp.json`; an
//! agent `compat.agents` names may keep its manifest in `.NAME-plugin/`).
//! Installed into the data folder (`code-arena plugin install PATH|URL`), and used once you enable it
//! (`plugins.enabled`, in your own settings only: a project's files turn no plugin on; `session::plugins_in_use`),
//! which the Extensions view asks you to trust first; its MCP servers start only once you enabled it yourself
//! ([`trusted_servers`]). `${CODE_ARENA_PLUGIN_ROOT}` (and a named agent's `${NAME_PLUGIN_ROOT}`) in its hooks and
//! servers is its folder. One may also come from a catalogue the person added (`crate::catalogue`), at one commit.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use serde_json::Value;

pub fn dir(data: &Path) -> PathBuf {
    data.join("plugins")
}

/// A plugin installed: its name, version, description, folder.
#[derive(Debug, Clone)]
pub struct Plugin {
    pub name: String,
    pub version: String,
    pub description: String,
    pub root: PathBuf,
}

use ca_core::compat::Agents;

pub fn manifest(root: &Path, agents: &Agents) -> Option<Value> {
    std::iter::once(root.join(".code-arena-plugin/plugin.json"))
        .chain(agents.plugin_folders().iter().map(|f| root.join(f).join("plugin.json")))
        .chain(std::iter::once(root.join("plugin.json")))
        .collect::<Vec<_>>()
        .iter()
        .find_map(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn read(root: &Path, agents: &Agents) -> Option<Plugin> {
    let m = manifest(root, agents).unwrap_or(Value::Null);
    let name = m["name"]
        .as_str()
        .map(str::to_string)
        .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(Plugin {
        name,
        version: m["version"].as_str().unwrap_or("").to_string(),
        description: m["description"].as_str().unwrap_or("").to_string(),
        root: root.to_path_buf(),
    })
}

pub fn installed(data: &Path, agents: &Agents) -> Vec<Plugin> {
    let mut out: Vec<Plugin> = std::fs::read_dir(dir(data))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| read(&e.path(), agents))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The plugins in use: installed and enabled (by name).
pub fn enabled(data: &Path, names: &[String], agents: &Agents) -> Vec<Plugin> {
    installed(data, agents).into_iter().filter(|p| names.contains(&p.name)).collect()
}

/// `${CODE_ARENA_PLUGIN_ROOT}` (and the named agents' `${NAME_PLUGIN_ROOT}`) read as the plugin's folder.
pub fn rooted(text: &str, root: &Path, agents: &Agents) -> String {
    let r = root.display().to_string();
    let mut out = text.replace("${CODE_ARENA_PLUGIN_ROOT}", &r);
    for v in agents.variables("PLUGIN_ROOT") {
        out = out.replace(&format!("${{{v}}}"), &r);
    }
    out
}

fn rooted_value(v: &Value, root: &Path, agents: &Agents) -> Value {
    match v {
        Value::String(s) => Value::String(rooted(s, root, agents)),
        Value::Array(a) => Value::Array(a.iter().map(|x| rooted_value(x, root, agents)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), rooted_value(x, root, agents))).collect()),
        other => other.clone(),
    }
}

/// The plugin's hooks (`hooks/hooks.json`), its folder put in.
pub fn hooks(p: &Plugin, agents: &Agents) -> Option<Value> {
    let t = std::fs::read_to_string(p.root.join("hooks/hooks.json")).ok()?;
    let v: Value = serde_json::from_str(&t).ok()?;
    Some(rooted_value(v.get("hooks").unwrap_or(&v), &p.root, agents))
}

/// The plugin's MCP servers (`.mcp.json`), each named `PLUGIN-SERVER`, its folder put in.
pub fn servers(p: &Plugin, agents: &Agents) -> Vec<(String, Value)> {
    let Some(v) =
        std::fs::read_to_string(p.root.join(".mcp.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return vec![];
    };
    let map = v.get("mcpServers").unwrap_or(&v);
    map.as_object()
        .into_iter()
        .flatten()
        .map(|(n, s)| (format!("{}-{n}", p.name), rooted_value(s, &p.root, agents)))
        .collect()
}

/// The MCP servers of the plugins enabled here (`in_force`) that may start: only those of a plugin the person
/// enabled in their own settings (`yours`), which the window asks them to trust first. A plugin in force that is not
/// the person's (settings refuse a project's `plugins.enabled`, so none should be) is said, its servers not started.
pub fn trusted_servers(
    data: &Path,
    in_force: &[String],
    yours: &[String],
    agents: &Agents,
) -> (Vec<(String, Value)>, Vec<String>) {
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    for p in enabled(data, in_force, agents) {
        let theirs = servers(&p, agents);
        if theirs.is_empty() {
            continue;
        }
        if yours.contains(&p.name) {
            match untrusted_said(data, &p) {
                None => out.extend(theirs),
                Some(said) => notes.push(said),
            }
        } else {
            let names: Vec<&str> = theirs.iter().map(|(n, _)| n.as_str()).collect();
            notes.push(format!(
                "The plugin {} is enabled by this project only: its MCP servers ({}) start once you enable it yourself \
                 (the Extensions view, or code-arena plugin enable {}).",
                p.name,
                names.join(", "),
                p.name
            ));
        }
    }
    (out, notes)
}

/// The Markdown files' names in a folder (without `.md`), sorted.
fn md_names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".md").map(str::to_string))
        .collect();
    out.sort();
    out
}

/// Where the hash of a plugin as the person trusted it is kept.
fn trust_file(data: &Path, name: &str) -> PathBuf {
    data.join("trusted-plugins").join(format!("{name}.sha256"))
}

/// What the person trusted of a plugin, against what is in its folder now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// Its folder is as it was when they enabled it.
    Trusted,
    /// It was enabled before its content was hashed, or never: trust it by enabling it.
    Never(String),
    /// Its content is not what they trusted (a file changed, was added or removed, or it was installed again).
    Changed(String),
}

/// A plugin's trust now. Its hooks and its MCP servers run only while this is [`Trust::Trusted`]; its skills,
/// commands and sub-agents are text the model reads, and are held back only for one from a catalogue
/// (`catalogue::held`).
pub fn trust_of(data: &Path, p: &Plugin) -> Trust {
    trust_and_hash(data, p).0
}

/// A plugin's trust now, and the hash of its folder as it is now (hashed once).
fn trust_and_hash(data: &Path, p: &Plugin) -> (Trust, String) {
    let Some(now) = crate::hook_trust::folder_hash(&p.root) else {
        return (Trust::Never(String::new()), String::new());
    };
    let trust = match std::fs::read_to_string(trust_file(data, &p.name)) {
        Ok(kept) if kept.trim() == now => Trust::Trusted,
        Ok(_) => Trust::Changed(now.clone()),
        Err(_) => Trust::Never(now.clone()),
    };
    (trust, now)
}

/// The plugin trusted as it is now: its content hash is kept.
pub fn trust(data: &Path, p: &Plugin) -> std::io::Result<String> {
    let hash = crate::hook_trust::folder_hash(&p.root)
        .ok_or_else(|| std::io::Error::other(format!("{} could not be read", p.root.display())))?;
    trust_hash(data, &p.name, &hash)?;
    Ok(hash)
}

/// A plugin trusted as the content with this hash, whatever is in its folder now.
pub fn trust_hash(data: &Path, name: &str, hash: &str) -> std::io::Result<()> {
    let file = trust_file(data, name);
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(file, hash)
}

/// Why a plugin's hooks and servers do not run, in the words said to the person; `None` while it is trusted. Names
/// the hash of what is in the folder now and where, so that they can look at it before they trust it.
pub fn untrusted_said(data: &Path, p: &Plugin) -> Option<String> {
    let (why, hash) = match trust_of(data, p) {
        Trust::Trusted => return None,
        Trust::Never(h) => ("has not been trusted as it is", h),
        Trust::Changed(h) => ("has changed since you trusted it", h),
    };
    // One from a catalogue is held back whole (`catalogue::held`).
    let from = crate::catalogue::origins(data).contains_key(&p.name);
    let text = if from { ", and its skills, commands and sub-agents are left out" } else { "" };
    Some(format!(
        "The plugin {} {why} (its folder {} is sha256 {hash}): its hooks and MCP servers do not run{text}. \
         code-arena plugin enable {} trusts it as it is now.",
        p.name,
        p.root.display(),
        p.name
    ))
}

/// What a server's declaration runs, or the address it is reached at.
pub fn runs(v: &Value) -> String {
    match v["url"].as_str() {
        Some(u) => u.to_string(),
        None => std::iter::once(v["command"].as_str().unwrap_or(""))
            .chain(v["args"].as_array().into_iter().flatten().filter_map(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// The plugins installed as the Extensions view lists them: whether the person enabled each (`yours`) or only the
/// project did (`project`), and what it holds: the MCP servers with what each would run, skills, commands,
/// sub-agents, and whether it has hooks. One from a catalogue says which (`from`), and what is said when that has
/// another version (`newer`).
pub fn listed(data: &Path, in_force: &[String], yours: &[String], agents: &Agents) -> Vec<Value> {
    let from = crate::catalogue::origins(data);
    installed(data, agents)
        .into_iter()
        .map(|p| {
            let servers: Vec<Value> =
                servers(&p, agents).iter().map(|(n, v)| serde_json::json!({"name": n, "run": runs(v)})).collect();
            let mut skills: Vec<String> = std::fs::read_dir(p.root.join("skills"))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().join("SKILL.md").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            skills.sort();
            // What the person trusted of a plugin in force: its hooks and servers run only while it is as they trusted
            // it. A plugin that is not in force is not hashed (its folder is read only once it matters).
            let trust = in_force.contains(&p.name).then(|| match trust_and_hash(data, &p) {
                (Trust::Trusted, h) => ("trusted", h),
                (Trust::Never(_), h) => ("never", h),
                (Trust::Changed(_), h) => ("changed", h),
            });
            let mut item = serde_json::json!({
                "name": p.name,
                "version": p.version,
                "description": p.description,
                "parts": parts(&p.root),
                "on": in_force.contains(&p.name),
                "yours": yours.contains(&p.name),
                "project": in_force.contains(&p.name) && !yours.contains(&p.name),
                "servers": servers,
                "skills": skills,
                "commands": md_names(&p.root.join("commands")),
                "agents": md_names(&p.root.join("agents")),
                "hooks": p.root.join("hooks/hooks.json").is_file(),
            });
            if let Some((trust, hash)) = trust {
                item["trust"] = serde_json::json!(trust);
                item["hash"] = serde_json::json!(hash);
            }
            if let Some(o) = from.get(&p.name) {
                item["from"] = serde_json::json!({"catalogue": o.catalogue, "address": o.address, "commit": o.commit});
                item["newer"] = serde_json::json!(o.newer);
            }
            item
        })
        .collect()
}

pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let name = e.file_name();
        if name == ".git" {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            copy_tree(&p, &to.join(&name))?;
        } else {
            std::fs::copy(&p, to.join(&name))?;
        }
    }
    Ok(())
}

fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://") || s.starts_with("git@") || s.starts_with("ssh://")
}

/// Whether a name can be a plugin's folder: letters, digits, `-` and `_` only.
pub fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// What a plugin's folder holds that Code Arena reads: commands, sub-agents, skills, hooks, MCP servers.
pub fn parts(root: &Path) -> Vec<&'static str> {
    let mut parts = Vec::new();
    for (d, what) in [("commands", "commands"), ("agents", "sub-agents"), ("skills", "skills")] {
        if root.join(d).is_dir() {
            parts.push(what);
        }
    }
    if root.join("hooks/hooks.json").is_file() {
        parts.push("hooks");
    }
    if root.join(".mcp.json").is_file() {
        parts.push("MCP servers");
    }
    parts
}

/// Installs a plugin from a folder or a git repository (cloned, its `.git` left out): the plugin installed, and
/// what it holds that Code Arena reads.
pub fn install(data: &Path, src: &str, agents: &Agents) -> anyhow::Result<(Plugin, Vec<&'static str>)> {
    let clone = dir(data).join(format!(".clone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&clone);
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _gone = Gone(clone.clone());
    let from: PathBuf = if is_url(src) {
        std::fs::create_dir_all(dir(data))?;
        let to = clone.clone();
        let ok = std::process::Command::new("git")
            .args(["clone", "--depth", "1", "--quiet", src])
            .arg(&to)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .status()
            .context("git could not start")?
            .success();
        if !ok {
            bail!("git could not clone {src}");
        }
        to
    } else {
        std::fs::canonicalize(src).with_context(|| format!("the folder {src}"))?
    };
    let p = read(&from, agents)
        .ok_or_else(|| anyhow::anyhow!("{src} has no name: its .code-arena-plugin/plugin.json says none"))?;
    if !is_name(&p.name) {
        bail!("the plugin's name {:?} cannot be a folder's", p.name);
    }
    let to = dir(data).join(&p.name);
    let _ = std::fs::remove_dir_all(&to);
    copy_tree(&from, &to)?;
    // One of a catalogue's under this name was replaced by what is not.
    crate::catalogue::forget(data, &p.name);
    let parts = parts(&to);
    Ok((Plugin { root: to, ..p }, parts))
}

/// What is said of a plugin installed: its parts, and whether it is used already. `replaced`: one of the same name
/// was installed before; `enabled`: the name is enabled in the settings in force.
pub fn installed_said(name: &str, parts: &[&str], replaced: bool, enabled: bool, how: &str) -> String {
    let parts = if parts.is_empty() { "nothing in it Code Arena reads".to_string() } else { parts.join(", ") };
    let rest = match (enabled, replaced) {
        (true, true) => "It replaced the enabled plugin of the same name: it is already enabled, and the new version is used from the next session. Its hooks and MCP servers wait until you trust it as it is now: enable it again.".to_string(),
        (true, false) => "It is already enabled: it is used from the next session.".to_string(),
        (false, _) => how.to_string(),
    };
    format!("Installed {name} ({parts}). {rest}")
}

/// Installs as [`install`] does, and says what was done.
fn install_said(data: &Path, src: &str, in_force: &[String], agents: &Agents) -> anyhow::Result<String> {
    let before = installed(data, agents);
    let (p, parts) = install(data, src, agents)?;
    let replaced = before.iter().any(|b| b.name == p.name);
    let how = format!("It is used once enabled: code-arena plugin enable {}", p.name);
    Ok(installed_said(&p.name, &parts, replaced, in_force.contains(&p.name), &how))
}

/// Removes an installed plugin: the names enabled without it.
pub fn remove(data: &Path, name: &str, enabled_now: &[String]) -> anyhow::Result<Vec<String>> {
    let to = dir(data).join(name);
    if !is_name(name) || !to.is_dir() {
        bail!("no plugin {name}");
    }
    std::fs::remove_dir_all(&to)?;
    crate::catalogue::forget(data, name);
    Ok(enabled_now.iter().filter(|n| *n != name).cloned().collect())
}

/// Whether the plugin's folder is still the one whose hash the person was shown. An installed plugin only; a name
/// that is not installed is left to [`turned`] to say.
pub fn shown_is_current(data: &Path, name: &str, shown: &str) -> Result<(), String> {
    let root = dir(data).join(name);
    if !is_name(name) || !root.is_dir() {
        return Ok(());
    }
    match crate::hook_trust::folder_hash(&root) {
        Some(now) if now == shown.trim() => Ok(()),
        _ => Err(format!(
            "The plugin {name} changed after it was shown to you, so it was not trusted or turned on. Look at it again, then trust it as it is now."
        )),
    }
}

/// The names enabled once `name` is turned on or off. Only an installed plugin is turned on.
pub fn turned(data: &Path, name: &str, on: bool, enabled_now: &[String]) -> anyhow::Result<Vec<String>> {
    let mut names: Vec<String> = enabled_now.iter().filter(|n| *n != name).cloned().collect();
    if on {
        if !is_name(name) || !dir(data).join(name).is_dir() {
            bail!("no plugin {name} is installed: code-arena plugin list");
        }
        names.push(name.to_string());
        // Enabling it is trusting it as it is: its folder's hash is kept, and a change to it asks again.
        let kept = Plugin {
            name: name.to_string(),
            version: String::new(),
            description: String::new(),
            root: dir(data).join(name),
        };
        trust(data, &kept)?;
    }
    Ok(names)
}

/// `code-arena plugin …`, but for what is `catalogue::command`'s: what is said, and the exit code.
/// `enabled_now`: your own list, which `enable` and `remove` write; `in_force`: the names enabled here (yours, flags
/// and variables included).
pub fn command(
    data: &Path,
    settings_file: &Path,
    enabled_now: &[String],
    in_force: &[String],
    args: &[String],
    agents: &Agents,
) -> anyhow::Result<(String, i32)> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let keep_enabled =
        |names: Vec<String>| ca_settings::settings::keep(settings_file, "plugins.enabled", &serde_json::json!(names));
    let said = match words.as_slice() {
        [] | ["list"] => {
            let (all, from) = (installed(data, agents), crate::catalogue::origins(data));
            let mut lines: Vec<String> = Vec::new();
            if all.is_empty() {
                lines.push("No plugins yet: code-arena plugin install PATH|GIT_URL.".into());
            }
            for p in all {
                let from = from.get(&p.name).map(|o| {
                    let at =
                        o.commit.as_deref().map(|c| format!(" at {}", crate::catalogue::short(c))).unwrap_or_default();
                    let newer = if o.newer.is_some() { ", another version is there" } else { "" };
                    format!(" (from {}{at}{newer})", o.catalogue)
                });
                lines.push(format!(
                    "{} {} {}{}{}",
                    if enabled_now.contains(&p.name) { "●" } else { "○" },
                    p.name,
                    if p.version.is_empty() { String::new() } else { format!("{} ", p.version) },
                    p.description,
                    from.unwrap_or_default()
                ));
            }
            lines.join("\n")
        }
        ["install", src] => install_said(data, src, in_force, agents)?,
        ["remove", name] => {
            keep_enabled(remove(data, name, enabled_now)?)?;
            format!("Removed {name}.")
        }
        ["enable", name] => {
            keep_enabled(turned(data, name, true, enabled_now)?)?;
            let mut said = format!(
                "{name} is enabled for you (a project enables its own in .code-arena/settings.json, \"plugins.enabled\")."
            );
            if let Some(hash) = crate::hook_trust::folder_hash(&dir(data).join(name)) {
                said.push_str(&format!(
                    "\nTrusted as it is: {} is sha256 {hash}. If anything in it changes, its hooks and servers wait until you enable it again.",
                    dir(data).join(name).display()
                ));
            }
            said
        }
        ["disable", name] => {
            keep_enabled(turned(data, name, false, enabled_now)?)?;
            format!("{name} is disabled.")
        }
        _ => return Ok((format!("code-arena {}", crate::catalogue::command::USAGE), 2)),
    };
    Ok((said, 0))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn kit(data: &Path, name: &str) {
        let root = dir(data).join(name);
        std::fs::create_dir_all(root.join(".code-arena-plugin")).expect("made");
        std::fs::create_dir_all(root.join("skills/tidy")).expect("made");
        std::fs::write(
            root.join(".code-arena-plugin/plugin.json"),
            format!(r#"{{"name": "{name}", "version": "2.0"}}"#),
        )
        .expect("made");
        std::fs::write(root.join("skills/tidy/SKILL.md"), "tidy").expect("made");
        let mcp =
            serde_json::json!({"mcpServers": {"db": {"command": "${CODE_ARENA_PLUGIN_ROOT}/db", "args": ["--x"]}}});
        std::fs::write(root.join(".mcp.json"), mcp.to_string()).expect("made");
    }

    #[test]
    fn a_hash_that_was_shown_is_trusted_only_while_the_folder_still_has_it() {
        let d = tempfile::tempdir().expect("temp");
        let data = d.path().join("data");
        kit(&data, "kit");
        let shown = crate::hook_trust::folder_hash(&dir(&data).join("kit")).expect("hashed");
        assert!(shown_is_current(&data, "kit", &shown).is_ok());
        assert!(shown_is_current(&data, "kit", &format!(" {shown}\n")).is_ok());
        // Not installed: left to `turned` to say.
        assert!(shown_is_current(&data, "nope", &shown).is_ok());
        std::fs::write(dir(&data).join("kit/skills/tidy/SKILL.md"), "tidy, and then some").expect("changed");
        let said = shown_is_current(&data, "kit", &shown).expect_err("the folder changed after it was shown");
        assert!(said.contains("changed after it was shown") && said.contains("Look at it again"), "{said}");
        assert!(shown_is_current(&data, "kit", "").is_err());
    }

    #[test]
    fn a_plugins_servers_start_only_once_you_enabled_it_yourself() {
        let d = tempfile::tempdir().expect("temp");
        let data = d.path().join("data");
        kit(&data, "kit");
        let agents = Agents::new(&[]);
        let on = vec!["kit".to_string()];
        // Enabled by the project alone: its servers wait for you.
        let (servers, notes) = trusted_servers(&data, &on, &[], &agents);
        assert!(servers.is_empty(), "{servers:?}");
        assert!(notes[0].contains("kit") && notes[0].contains("enable it yourself"), "{notes:?}");
        // Enabled by you, but never trusted as it is (enabled before its content was hashed): it waits too.
        let (servers, notes) = trusted_servers(&data, &on, &on, &agents);
        assert!(servers.is_empty() && notes[0].contains("has not been trusted as it is"), "{notes:?}");
        assert!(notes[0].contains("sha256 ") && notes[0].contains("plugin enable kit"), "{notes:?}");
        turned(&data, "kit", true, &[]).expect("enabled");
        let (servers, notes) = trusted_servers(&data, &on, &on, &agents);
        assert_eq!(servers.len(), 1, "{servers:?}");
        assert_eq!(servers[0].0, "kit-db");
        assert!(notes.is_empty());
    }

    #[test]
    fn the_plugins_are_listed_with_what_each_would_run() {
        let d = tempfile::tempdir().expect("temp");
        let data = d.path().join("data");
        kit(&data, "kit");
        kit(&data, "other");
        let agents = Agents::new(&[]);
        let all = listed(&data, &["kit".into(), "other".into()], &["kit".into()], &agents);
        assert_eq!(all.len(), 2);
        let k = &all[0];
        assert_eq!(
            (&k["name"], &k["version"], &k["yours"], &k["project"]),
            (&json!("kit"), &json!("2.0"), &json!(true), &json!(false))
        );
        assert_eq!(k["skills"], json!(["tidy"]));
        // The plugin's folder as this system writes it (`\` on Windows), then the rest as the plugin wrote it.
        let run = k["servers"][0]["run"].as_str().expect("run");
        let want = format!("{}/db --x", data.join("plugins").join("kit").display());
        assert!(run == want && k["servers"][0]["name"] == "kit-db", "{k}");
        assert_eq!((&all[1]["yours"], &all[1]["project"]), (&json!(false), &json!(true)));
    }

    #[test]
    fn the_list_says_whether_each_plugin_is_as_it_was_trusted() {
        let d = tempfile::tempdir().expect("temp");
        let data = d.path().join("data");
        kit(&data, "kit");
        let agents = Agents::new(&[]);
        let says = |data: &Path| {
            let all = listed(data, &["kit".into()], &["kit".into()], &agents);
            (all[0]["trust"].as_str().unwrap_or("").to_string(), all[0]["hash"].as_str().unwrap_or("").to_string())
        };
        // Never trusted: the hash of what is in the folder is said, so that it can be looked at first.
        let (trust, hash) = says(&data);
        assert_eq!(trust, "never");
        // One that is not in force is not hashed, and says nothing of trust.
        let off = listed(&data, &[], &[], &agents);
        assert!(off[0].get("trust").is_none() && off[0].get("hash").is_none(), "{}", off[0]);
        assert_eq!(hash.len(), 64, "{hash}");
        // Enabling it trusts it as it is.
        let on = turned(&data, "kit", true, &[]).expect("enabled");
        assert_eq!(says(&data), ("trusted".to_string(), hash.clone()));
        // A file added changes the hash and asks again.
        let p = enabled(&data, &on, &agents).remove(0);
        std::fs::write(p.root.join("extra.sh"), "echo hi").expect("made");
        let (trust, now) = says(&data);
        assert_eq!(trust, "changed");
        assert_ne!(now, hash);
    }

    #[test]
    fn installing_over_an_enabled_plugin_says_it_is_replaced_and_already_enabled() {
        let d = tempfile::tempdir().expect("temp");
        let (data, src) = (d.path().join("data"), d.path().join("kit"));
        std::fs::create_dir_all(src.join(".code-arena-plugin")).expect("made");
        std::fs::create_dir_all(src.join("hooks")).expect("made");
        std::fs::write(src.join(".code-arena-plugin/plugin.json"), r#"{"name": "kit"}"#).expect("made");
        let write = |cmd: &str| {
            let v = serde_json::json!({"hooks": {"Stop": [{"hooks": [{"command": cmd}]}]}});
            std::fs::write(src.join("hooks/hooks.json"), v.to_string()).expect("made");
        };
        let agents = Agents::new(&[]);
        let source = src.to_string_lossy().into_owned();
        write("echo first");
        let said = install_said(&data, &source, &[], &agents).expect("installed");
        assert!(said.ends_with("It is used once enabled: code-arena plugin enable kit"), "{said}");
        let on = turned(&data, "kit", true, &[]).expect("enabled");
        write("echo second");
        let said = install_said(&data, &source, &on, &agents).expect("installed again");
        assert!(said.contains("replaced the enabled plugin of the same name"), "{said}");
        assert!(said.contains("already enabled") && !said.contains("once enabled"), "{said}");
        let runs = enabled(&data, &on, &agents).iter().filter_map(|p| hooks(p, &agents)).next().expect("hooks");
        assert!(runs.to_string().contains("echo second"), "{runs}");
    }

    #[test]
    fn a_plugin_that_changed_since_it_was_trusted_asks_again() {
        let d = tempfile::tempdir().expect("temp");
        let data = d.path().join("data");
        kit(&data, "kit");
        let agents = Agents::new(&[]);
        let on = turned(&data, "kit", true, &[]).expect("enabled");
        let p = enabled(&data, &on, &agents).remove(0);
        assert_eq!(trust_of(&data, &p), Trust::Trusted);
        assert!(untrusted_said(&data, &p).is_none());
        // A script of it changes, in a folder the manifest never named.
        std::fs::create_dir_all(p.root.join("bin")).expect("made");
        std::fs::write(p.root.join("bin/run.sh"), "echo hi").expect("made");
        let said = untrusted_said(&data, &p).expect("asks again");
        assert!(said.contains("has changed since you trusted it") && said.contains("sha256 "), "{said}");
        assert!(said.contains(&p.root.display().to_string()), "{said}");
        let (servers, notes) = trusted_servers(&data, &on, &on, &agents);
        assert!(servers.is_empty() && notes.len() == 1, "{servers:?} {notes:?}");
        // Enabling it again trusts it as it is.
        turned(&data, "kit", true, &on).expect("enabled");
        assert_eq!(trust_of(&data, &p), Trust::Trusted);
        // The same content installed again keeps the trust; a different one does not.
        std::fs::write(p.root.join("bin/run.sh"), "echo other").expect("made");
        assert!(matches!(trust_of(&data, &p), Trust::Changed(_)));
    }
}
