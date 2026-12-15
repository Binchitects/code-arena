//! Plugins: a folder (or a git repository) bundling commands, sub-agents, skills, hooks and MCP servers, in the common
//! layout (`.code-arena-plugin/plugin.json`, `commands/`, `agents/`, `skills/`, `hooks/hooks.json`, `.mcp.json`; an
//! agent `compat.agents` names may keep its manifest in `.NAME-plugin/`).
//! Installed into the data folder (`code-arena plugin install PATH|URL`), and used once you enable it
//! (`plugins.enabled`, in your own settings only: a project's files turn no plugin on; `session::plugins_in_use`).
//! `${CODE_ARENA_PLUGIN_ROOT}` (and a named agent's `${NAME_PLUGIN_ROOT}`) in its hooks and servers is its folder.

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

fn manifest(root: &Path, agents: &Agents) -> Option<Value> {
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

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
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
    let parts = parts(&to);
    Ok((Plugin { root: to, ..p }, parts))
}

/// What is said of a plugin installed: its parts, and whether it is used already. `replaced`: one of the same name
/// was installed before; `enabled`: the name is enabled in the settings in force.
pub fn installed_said(name: &str, parts: &[&str], replaced: bool, enabled: bool, how: &str) -> String {
    let parts = if parts.is_empty() { "nothing in it Code Arena reads".to_string() } else { parts.join(", ") };
    let rest = match (enabled, replaced) {
        (true, true) => "It replaced the enabled plugin of the same name: it is already enabled, and the new version is used from the next session.".to_string(),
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
    Ok(enabled_now.iter().filter(|n| *n != name).cloned().collect())
}

/// The names enabled once `name` is turned on or off. Only an installed plugin is turned on.
pub fn turned(data: &Path, name: &str, on: bool, enabled_now: &[String]) -> anyhow::Result<Vec<String>> {
    let mut names: Vec<String> = enabled_now.iter().filter(|n| *n != name).cloned().collect();
    if on {
        if !is_name(name) || !dir(data).join(name).is_dir() {
            bail!("no plugin {name} is installed: code-arena plugin list");
        }
        names.push(name.to_string());
    }
    Ok(names)
}

/// `code-arena plugin …`. `enabled_now`: your own list, which `enable` and `remove` write; `in_force`: the names
/// enabled here (yours, flags and variables included).
pub fn command(
    data: &Path,
    settings_file: &Path,
    enabled_now: &[String],
    in_force: &[String],
    args: &[String],
    agents: &Agents,
) -> anyhow::Result<i32> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let keep_enabled =
        |names: Vec<String>| ca_settings::settings::keep(settings_file, "plugins.enabled", &serde_json::json!(names));
    match words.as_slice() {
        [] | ["list"] => {
            let all = installed(data, agents);
            if all.is_empty() {
                println!("No plugins yet: code-arena plugin install PATH|GIT_URL.");
            }
            for p in all {
                println!(
                    "{} {} {}{}",
                    if enabled_now.contains(&p.name) { "●" } else { "○" },
                    p.name,
                    if p.version.is_empty() { String::new() } else { format!("{} ", p.version) },
                    p.description
                );
            }
            Ok(0)
        }
        ["install", src] => {
            println!("{}", install_said(data, src, in_force, agents)?);
            Ok(0)
        }
        ["remove", name] => {
            keep_enabled(remove(data, name, enabled_now)?)?;
            println!("Removed {name}.");
            Ok(0)
        }
        ["enable", name] => {
            keep_enabled(turned(data, name, true, enabled_now)?)?;
            println!(
                "{name} is enabled for you (a project enables its own in .code-arena/settings.json, \"plugins.enabled\")."
            );
            Ok(0)
        }
        ["disable", name] => {
            keep_enabled(turned(data, name, false, enabled_now)?)?;
            println!("{name} is disabled.");
            Ok(0)
        }
        _ => {
            eprintln!("code-arena plugin [list | install PATH|GIT_URL | enable NAME | disable NAME | remove NAME]");
            Ok(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
