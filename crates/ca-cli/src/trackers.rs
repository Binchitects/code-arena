//! `code-arena mcp add jira` and `mcp add linear`: the makers' own hosted MCP servers, written as ordinary entries of
//! `mcpServers` in the person's settings (`docs/trackers.md`). Nothing is asked of the network here, and what is written
//! is signed in to like any other server (`docs/mcp-sign-in.md`).

use anyhow::{Context as _, bail};
use clap::ValueEnum;
use serde_json::{Map, Value, json};

use crate::app::App;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Tracker {
    Jira,
    Linear,
}

impl Tracker {
    fn name(self) -> &'static str {
        match self {
            Tracker::Jira => "jira",
            Tracker::Linear => "linear",
        }
    }

    /// The address as the maker's own documentation gives it, read on 2026-12-23:
    /// developer.atlassian.com/cloud/rovo-mcp/guides/getting-started and linear.app/docs/mcp.
    fn url(self) -> &'static str {
        match self {
            Tracker::Jira => "https://mcp.atlassian.com/v2/mcp",
            Tracker::Linear => "https://mcp.linear.app/mcp",
        }
    }

    fn note(self) -> &'static str {
        match self {
            Tracker::Jira => {
                "It is Atlassian's server for Jira Cloud and your other Atlassian products; a Jira on your company's own \
                 machines is not reached by it. Your organization's admins may have to allow the sign-in."
            }
            Tracker::Linear => "The server may change issues as you may.",
        }
    }
}

/// The servers with this one among them; none when it is there already. One of the same name that is another server is
/// never written over.
fn with(servers: &Value, t: Tracker, name: &str) -> anyhow::Result<Option<Value>> {
    let mut all = match servers {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => bail!("mcpServers in your settings is not an object: nothing was changed"),
    };
    if let Some(have) = all.get(name) {
        if have["url"].as_str().map(|u| u.trim_end_matches('/')) == Some(t.url()) {
            return Ok(None);
        }
        bail!("you have another MCP server named {name:?}: nothing was changed. --name NAME writes this one beside it");
    }
    all.insert(name.to_string(), json!({"url": t.url()}));
    Ok(Some(Value::Object(all)))
}

/// `code-arena mcp add TRACKER [--name NAME]`.
pub fn add(app: &App, t: Tracker, name: Option<&str>) -> anyhow::Result<i32> {
    let name = name.unwrap_or(t.name());
    // The names a server's tools can carry, and that a command can show as they are.
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        bail!("--name {name:?}: letters, digits, - and _ only");
    }
    if crate::import::RESERVED.contains(&name) {
        bail!("{name:?} is a name Code Arena keeps for its own servers: give another");
    }
    let file = app.paths.settings_file();
    // The file as it is now, and only when it can be read whole: what is in it is never written over unread.
    let now = match std::fs::read_to_string(&file) {
        Ok(t) if t.trim().is_empty() => Value::Null,
        Ok(t) => ca_settings::jsonc::parse(&t)
            .with_context(|| format!("{} cannot be read as settings: nothing was changed", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(e) => return Err(e).with_context(|| format!("{} could not be read", file.display())),
    };
    match with(&now["mcpServers"], t, name)? {
        Some(all) => {
            ca_settings::settings::keep(&file, "mcpServers", &all)?;
            println!("Wrote the MCP server {name} ({}) to mcpServers in {}.", t.url(), file.display());
        }
        None => println!("{name} ({}) is in your mcpServers already.", t.url()),
    }
    println!("{}", t.note());
    if let Some(allowed) = app.settings.managed().and_then(ca_settings::Managed::mcp_allowed)
        && !allowed.iter().any(|a| a == name)
    {
        println!("It will not start: mcp.allowedServers of your organization's settings does not name {name}.");
        return Ok(0);
    }
    println!("Sign in with: {}", crate::mcp_auth::command::to_run(name, None));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tracker_joins_the_servers_that_are_there_and_never_replaces_one() {
        let have = json!({"mine": {"command": "x"}});
        let all = with(&have, Tracker::Linear, "linear").expect("ok").expect("changed");
        assert_eq!(all, json!({"mine": {"command": "x"}, "linear": {"url": "https://mcp.linear.app/mcp"}}));
        assert!(with(&all, Tracker::Linear, "linear").expect("ok").is_none(), "there already");
        let other = json!({"jira": {"url": "https://jira.example.com/mcp"}});
        assert!(with(&other, Tracker::Jira, "jira").is_err());
        assert!(with(&other, Tracker::Jira, "jira-cloud").expect("ok").is_some());
        assert!(with(&json!([]), Tracker::Jira, "jira").is_err());
    }
}
