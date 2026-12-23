//! `code-arena mcp login NAME` and `mcp logout NAME`, and `/mcp login NAME` and `/mcp logout NAME` in a session.

use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use clap::Subcommand;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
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
    /// Write an issue tracker's own hosted MCP server to mcpServers in your settings (see docs/trackers.md); then sign
    /// in with login.
    Add {
        #[arg(value_enum)]
        tracker: crate::trackers::Tracker,
        /// Its name in mcpServers, when it is not to be the tracker's.
        #[arg(long)]
        name: Option<String>,
    },
    /// This program as an MCP server over stdin and stdout, for another agent to give tasks to: they work in the folder
    /// of -C and nowhere else, in plan mode unless you give --mode (see docs/mcp-serve.md). Give both before or after
    /// `mcp serve`: a caller can change neither.
    Serve,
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

/// Lines the person types, read beside what goes on until nobody listens.
fn typed() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        loop {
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
    let name = match &c {
        McpCommand::Login { name, .. } | McpCommand::Logout { name } => name.clone(),
        McpCommand::Add { tracker, name } => return crate::trackers::add(app, *tracker, name.as_deref()),
        // `main` starts it: it needs the options of every session.
        McpCommand::Serve => bail!("code-arena mcp serve -C FOLDER"),
    };
    let (servers, notes) = crate::servers::configured(app, &[], Default::default());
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
                pasted: Some(typed()),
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
        _ => println!("{}", signed_out(auth, &name).await?),
    }
    Ok(0)
}

async fn signed_out(auth: &Auth, name: &str) -> anyhow::Result<String> {
    let had = auth.logout().await.map_err(|e| anyhow::anyhow!("the sign-in to {name} is not forgotten: {e}"))?;
    Ok(if had { format!("Signed out of {name}.") } else { format!("There was no sign-in to {name}.") })
}

/// `/mcp login …` or `/mcp logout …` taken apart: the word, and the server's name.
fn words_of(rest: &str) -> Option<(&str, &str)> {
    let (what, name) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(w, n)| (w, n.trim()));
    matches!(what, "login" | "logout").then_some((what, name))
}

/// `/mcp logout NAME` in a conversation, and what `/mcp login NAME` says where no terminal reads the person's keys
/// (`in_terminal` does it where one does); false for anything else. What goes wrong is said: it ends nothing.
pub async fn in_session(servers: &Servers, rest: &str, ui: &Ui) -> bool {
    let Some((what, name)) = words_of(rest) else { return false };
    if name.is_empty() {
        ui.say(&format!("/mcp {what} NAME: the server's name in mcpServers."));
        return true;
    }
    let auth = match find(servers, name) {
        Ok((_, auth)) => auth,
        Err(e) => {
            ui.say(&format!("{e}."));
            return true;
        }
    };
    if what == "login" {
        ui.say(&format!(
            "A sign-in is made in a terminal: run {} there. The server joins this session by itself then.",
            to_run(name, None)
        ));
    } else {
        ui.say(&signed_out(auth, name).await.unwrap_or_else(|e| format!("{e}.")));
    }
    true
}

/// What a key does while an address may be pasted.
#[derive(Debug, PartialEq)]
enum Typed {
    More,
    Line(String),
    Cancel,
}

/// A key or a paste of the person's, taken into `line`. It is not drawn: the address holds the sign-in's code.
fn take(line: &mut String, ev: &Event) -> Typed {
    match ev {
        // A terminal that brackets a paste gives it whole: it is the address, with no Enter waited for.
        Event::Paste(text) => {
            line.push_str(text);
            if text.trim().is_empty() { Typed::More } else { Typed::Line(std::mem::take(line)) }
        }
        Event::Key(k) if k.kind == KeyEventKind::Press => {
            let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
            match k.code {
                KeyCode::Esc => return Typed::Cancel,
                KeyCode::Char('c' | 'd') if ctrl => return Typed::Cancel,
                KeyCode::Enter => return Typed::Line(std::mem::take(line)),
                KeyCode::Backspace => {
                    line.pop();
                }
                KeyCode::Char(c) if !ctrl => line.push(c),
                _ => {}
            }
            Typed::More
        }
        _ => Typed::More,
    }
}

/// `/mcp login NAME` in the terminal's conversation, whose keys (`keys`) nothing else may read; false for anything
/// else. The person can stop it (Esc, Ctrl+C), and what goes wrong is said: the conversation goes on.
pub async fn in_terminal(servers: &Servers, line: &str, ui: Ui, keys: &mut mpsc::UnboundedReceiver<Event>) -> bool {
    let rest = line.trim().strip_prefix("/mcp").filter(|r| r.starts_with(char::is_whitespace)).map(str::trim);
    let Some(("login", name)) = rest.and_then(words_of) else { return false };
    if name.is_empty() {
        return false;
    }
    let (server, auth) = match find(servers, name) {
        Ok(found) => found,
        Err(e) => {
            ui.say(&format!("{e}."));
            return true;
        }
    };
    let open = crate::browser_open::seen().then(|| Arc::new(crate::browser_open::open) as Open);
    let signed = with_keys(auth, open, ui, keys).await;
    match signed {
        Some(Ok(kept)) => {
            ui.say(&told(name, kept.as_deref()));
            server.retry();
        }
        Some(Err(e)) => ui.say(&format!("Not signed in to {name}: {e}.")),
        None => ui.say(&format!("Not signed in to {name}: cancelled.")),
    }
    true
}

/// The sign-in beside the person's keys; none when they stopped it.
pub(super) async fn with_keys(
    auth: &Auth,
    open: Option<Open>,
    ui: Ui,
    keys: &mut mpsc::UnboundedReceiver<Event>,
) -> Option<Result<Option<String>, String>> {
    let (tx, rx) = mpsc::unbounded_channel();
    let say = Arc::new(move |s: &str| ui.say(s));
    ui.say("Esc stops the sign-in. What you paste is not shown.");
    let mut signing = std::pin::pin!(auth.login(Asked { open, pasted: Some(rx), scope: None, wait: WAIT, say }));
    let mut line = String::new();
    loop {
        tokio::select! {
            r = &mut signing => return Some(r.map(|s| s.kept)),
            Some(ev) = keys.recv() => match take(&mut line, &ev) {
                Typed::More => {}
                Typed::Line(l) => {
                    let _ = tx.send(l);
                }
                Typed::Cancel => return None,
            },
        }
    }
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

    #[test]
    fn a_pasted_address_is_taken_whole_or_key_by_key_and_esc_stops() {
        use crossterm::event::KeyEvent;
        let mut line = String::new();
        let key = |c, m| Event::Key(KeyEvent::new(c, m));
        assert_eq!(take(&mut line, &Event::Paste("http://x/?a\r\n".into())), Typed::Line("http://x/?a\r\n".into()));
        for c in "abc".chars() {
            assert_eq!(take(&mut line, &key(KeyCode::Char(c), KeyModifiers::NONE)), Typed::More);
        }
        assert_eq!(take(&mut line, &key(KeyCode::Backspace, KeyModifiers::NONE)), Typed::More);
        assert_eq!(take(&mut line, &key(KeyCode::Enter, KeyModifiers::NONE)), Typed::Line("ab".into()));
        assert_eq!(take(&mut line, &key(KeyCode::Esc, KeyModifiers::NONE)), Typed::Cancel);
        assert_eq!(take(&mut line, &key(KeyCode::Char('c'), KeyModifiers::CONTROL)), Typed::Cancel);
    }

    #[tokio::test]
    async fn a_conversation_goes_on_when_a_sign_in_cannot_be_made_and_a_window_names_the_command() {
        let dir = tempfile::tempdir().expect("dir");
        let url = "https://h.test/mcp";
        let auth = Auth::new("docs", url, &[], Default::default(), None, dir.path(), super::super::Kept::Given(None));
        let spec = Spec::Http { url: url.into(), key: None, headers: vec![], live: None, ca: None };
        let servers: Servers = Arc::new(vec![crate::servers::tests::signed("docs", spec, auth.expect("auth"))]);
        let cap = Ui::capture();
        assert!(!in_session(&servers, "", &cap.ui).await);
        for (rest, said) in [("login nobody", "nobody"), ("login", "NAME"), ("logout docs", "no sign-in to docs")] {
            assert!(in_session(&servers, rest, &cap.ui).await);
            assert!(cap.text().contains(said), "{rest}");
        }
        // A window's lines are said only once the command is over, and its input is the protocol's: nothing waits.
        assert!(in_session(&servers, "login docs", &cap.ui).await);
        assert!(cap.text().contains("run code-arena mcp login docs"));
        let (_tx, mut keys) = mpsc::unbounded_channel();
        assert!(in_terminal(&servers, "/mcp login nobody", cap.ui, &mut keys).await);
        assert!(cap.text().contains("nobody"));
        assert!(!in_terminal(&servers, "/mcp logout docs", cap.ui, &mut keys).await);
        assert!(!in_terminal(&servers, "/mcp", cap.ui, &mut keys).await);
    }
}
