//! `code-arena mcp login NAME` and `mcp logout NAME`, and `/mcp login NAME` and `/mcp logout NAME` in a session.

use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use clap::Subcommand;
use tokio::sync::mpsc;

use super::Auth;
use super::discover::clean;
use super::flow::{Asked, Open};
use crate::app::App;
use crate::servers::{Server, Servers, Spec};
use crate::ui::Ui;

/// How long the browser is waited for.
const WAIT: Duration = Duration::from_secs(600);

#[derive(Subcommand)]
pub enum McpCommand {
    /// Sign in to one of your MCP servers (mcpServers, over HTTP) in your browser; kept in the system's keyring.
    Login {
        /// The server's name in mcpServers.
        name: String,
        /// Ask for these scopes too (one text, a space between two), when the server says it needs more access.
        #[arg(long)]
        scope: Option<String>,
        /// Open no browser: print the address, and take the address it ends at, pasted (what SSH does by itself).
        #[arg(long)]
        no_browser: bool,
    },
    /// Forget a server's sign-in, and tell its authorization server.
    Logout {
        /// The server's name in mcpServers.
        name: String,
    },
}

/// Whether a text can be shown in a command to copy as it is, whatever shell reads it.
fn bare(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/'))
}

/// The command that signs in to a server, with the scopes it needs besides when it said some.
pub fn to_run(name: &str, scope: Option<&str>) -> String {
    // A server's own words are put in a command only when they are plain ones.
    let named = if bare(name) { name } else { "with its name" };
    let words: Vec<&str> = scope.unwrap_or_default().split_whitespace().collect();
    if words.is_empty() || !words.iter().all(|w| bare(w)) {
        return format!("code-arena mcp login {named}");
    }
    format!("code-arena mcp login {named} --scope \"{}\"", words.join(" "))
}

/// Where a server stands that needs its person: what to run, and what the server said.
pub fn needs(name: &str, said: &str, scope: Option<&str>) -> String {
    let what = if scope.is_some() { "needs sign-in with more access" } else { "needs sign-in" };
    let said = clean(said.trim(), 120);
    let said = if said.is_empty() { String::new() } else { format!(" (it says: {said})") };
    format!("{what}: run {}{said}", to_run(name, scope))
}

/// The server of that name, and its sign-in; or why it has none.
fn find<'a>(servers: &'a [Server], name: &str) -> anyhow::Result<(&'a Server, &'a Auth)> {
    let Some(s) = servers.iter().find(|s| s.name == name) else {
        let all: Vec<&str> = servers.iter().filter(|s| s.auth.is_some()).map(|s| s.name.as_str()).collect();
        if all.is_empty() {
            bail!("no MCP server {name:?} is turned on, and none of mcpServers takes a sign-in");
        }
        bail!("no MCP server {name:?} is turned on; those a sign-in may be made to: {}", all.join(", "));
    };
    match (&s.auth, &s.spec) {
        (Some(a), _) => Ok((s, a)),
        (None, Spec::Stdio(_)) => bail!("{name} is run as a program on this machine: it signs in its own way"),
        (None, _) if !s.prefixed => bail!("{name} is signed in to with code-arena login"),
        (None, _) => bail!(
            "{name} is used with the key in its settings, or its address is not https: a sign-in is made to a server \
             over https with no Authorization header"
        ),
    }
}

/// Lines the person types, read beside what goes on: `most` of them, or until nobody listens.
fn typed(most: usize) -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for _ in 0..most {
            let mut line = String::new();
            match std::io::stdin().read_line(&mut line) {
                Ok(n) if n > 0 && tx.send(line).is_ok() => {}
                _ => return,
            }
        }
    });
    rx
}

/// What the person is told once signed in.
fn told(name: &str, kept: Option<&str>) -> String {
    match kept {
        Some(k) => format!("Signed in to {name}. It is kept in {k}; code-arena mcp logout {name} forgets it."),
        None => format!(
            "Signed in to {name}, for this session only: this system has no keyring that could keep it, and it is not \
             written anywhere else."
        ),
    }
}

/// `code-arena mcp …`.
pub async fn command(app: &App, c: McpCommand) -> anyhow::Result<i32> {
    let (servers, notes) = crate::servers::configured(app, &[], Default::default());
    let name = match &c {
        McpCommand::Login { name, .. } | McpCommand::Logout { name } => name.clone(),
    };
    for n in notes.iter().filter(|n| n.contains(&format!("{name:?}"))) {
        eprintln!("{n}");
    }
    let (_, auth) = find(&servers, &name)?;
    match c {
        McpCommand::Login { scope, no_browser, .. } => {
            if !auth.keeps() {
                bail!(
                    "this system has no keyring to keep a sign-in in (on Linux: the program secret-tool, of \
                     libsecret, and a keyring that runs). In a conversation, /mcp login {name} signs in for as long \
                     as it lasts"
                );
            }
            let browser = !no_browser && crate::browser_open::seen();
            let asked = Asked {
                open: browser.then(|| Arc::new(crate::browser_open::open) as Open),
                pasted: Some(typed(usize::MAX)),
                paste_only: false,
                scope,
                wait: WAIT,
                say: Arc::new(|s| println!("{s}")),
            };
            let signed = auth.login(asked).await.map_err(|e| anyhow::anyhow!("not signed in to {name}: {e}"))?;
            match signed.kept {
                Some(k) => println!("{}", told(&name, Some(&k))),
                None => bail!("the keyring did not keep the sign-in to {name}: nothing was written anywhere else"),
            }
        }
        McpCommand::Logout { .. } => println!("{}", signed_out(auth, &name).await?),
    }
    Ok(0)
}

async fn signed_out(auth: &Auth, name: &str) -> anyhow::Result<String> {
    let had = auth.logout().await.map_err(|e| anyhow::anyhow!("the sign-in to {name} is not forgotten: {e}"))?;
    Ok(if had { format!("Signed out of {name}.") } else { format!("There was no sign-in to {name}.") })
}

/// `/mcp login NAME` and `/mcp logout NAME` in the terminal's conversation; false for anything else.
pub async fn in_session(servers: &Servers, words: &str, ui: &Ui) -> anyhow::Result<bool> {
    let (what, name) = words.split_once(' ').map(|(w, n)| (w, n.trim())).unwrap_or((words, ""));
    if !matches!(what, "login" | "logout") {
        return Ok(false);
    }
    if name.is_empty() {
        bail!("/mcp {what} NAME: the server's name in mcpServers");
    }
    let (server, auth) = find(servers, name)?;
    if what == "logout" {
        ui.say(&signed_out(auth, name).await?);
        return Ok(true);
    }
    // The conversation reads the keys itself: a line is read here only where no browser can come back by itself.
    let browser = crate::browser_open::seen();
    let say = *ui;
    let asked = Asked {
        open: browser.then(|| Arc::new(crate::browser_open::open) as Open),
        pasted: (!browser).then(|| typed(1)),
        paste_only: !browser,
        scope: None,
        wait: if browser { Duration::from_secs(300) } else { WAIT },
        say: Arc::new(move |s| say.say(s)),
    };
    let signed = auth.login(asked).await.map_err(|e| anyhow::anyhow!("Not signed in to {name}: {e}"))?;
    ui.say(&told(name, signed.kept.as_deref()));
    server.retry();
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_to_run_holds_only_plain_words_of_a_server() {
        assert_eq!(to_run("docs", None), "code-arena mcp login docs");
        assert_eq!(to_run("docs", Some("a:read b")), "code-arena mcp login docs --scope \"a:read b\"");
        assert_eq!(to_run("docs", Some("a $(rm)")), "code-arena mcp login docs");
        assert_eq!(to_run("a;b", None), "code-arena mcp login with its name");
        assert_eq!(needs("docs", "", None), "needs sign-in: run code-arena mcp login docs");
        assert!(needs("docs", "key\u{1b}[2J", Some("x")).ends_with("--scope \"x\" (it says: key[2J)"));
    }
}
