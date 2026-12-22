//! `code-arena notify test` and `code-arena notify token`.

use anyhow::bail;
use ca_core::Secret;
use ca_settings::schema;
use clap::Subcommand;
use std::io::IsTerminal as _;

use super::{PROGRAM_WAIT, Push, SERVICE, Sender, What};
use crate::app::App;

#[derive(Subcommand)]
pub enum NotifyCommand {
    /// Send one notice now by every way that is set (notify.push, notify.desktop), and say what came of each.
    Test,
    /// Keep the token your push server asks for in the system's keyring (asked without showing it, or read from a pipe);
    /// then "token": "keyring" in notify.push uses it.
    Token {
        /// Take the kept one away instead.
        #[arg(long)]
        forget: bool,
    },
}

/// How long the keyring may take when the person is there to unlock it.
const UNLOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

pub async fn command(app: &App, c: NotifyCommand) -> anyhow::Result<i32> {
    match c {
        NotifyCommand::Test => test(app).await,
        NotifyCommand::Token { forget } => token(app, forget).await,
    }
}

async fn test(app: &App) -> anyhow::Result<i32> {
    let folder = std::env::current_dir().unwrap_or_default();
    let Some(sender) = Sender::of(&app.settings, &app.paths.config, &folder, true) else {
        println!(
            "No notice is set. In {}: \"notify.push\": {{\"url\": \"https://SERVER/TOPIC\"}} pushes one, and \
             \"notify.desktop\": true says one on the desktop from the terminal's chat.",
            app.paths.settings_file().display()
        );
        return Ok(1);
    };
    let said = tokio::task::spawn_blocking(move || {
        std::thread::spawn(move || sender.send(What::Test, Default::default())).join().unwrap_or_default()
    })
    .await?;
    for s in &said {
        println!("{}", s.line());
    }
    Ok(i32::from(said.is_empty() || said.iter().any(|s| s.result.is_err())))
}

async fn token(app: &App, forget: bool) -> anyhow::Result<i32> {
    // The address alone: its token may be named in a way that does not hold yet.
    let mut set = app.settings.persons(&schema::NOTIFY_PUSH);
    if let Some(o) = set.as_object_mut() {
        o.remove("token");
    }
    let Some(push) = Push::of(&set, ca_settings::env::named).map_err(anyhow::Error::msg)? else {
        bail!("set the address first: \"notify.push\": {{\"url\": \"https://SERVER/TOPIC\"}} in your settings.json");
    };
    let Some(keyring) = ca_tools::vm::login::Keyring::here() else {
        bail!(
            "this system has no keyring (on Linux: the program secret-tool, of libsecret, and a keyring that runs): \
             name a variable in notify.push instead, \"token\": \"${{NAME}}\""
        );
    };
    let host = &push.host;
    if forget {
        let r = ca_tools::vm::run::exec(&keyring.remove_in(SERVICE, "server", host), PROGRAM_WAIT).await;
        if !r.ok() {
            bail!("{} had no token for {host} to take away, or did not let it go", keyring.name());
        }
        println!("The token for {host} is gone from {}.", keyring.name());
        return Ok(0);
    }
    let typed = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(format!("The token {host} gave you (not shown): "))?
    } else {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        line
    };
    let typed = Secret::new(typed.trim());
    if typed.is_empty() {
        bail!("no token was given: nothing was kept");
    }
    let label = format!("Code Arena: notices through {host}");
    let r =
        ca_tools::vm::run::exec(&keyring.store_in(SERVICE, "server", host, &label, typed.expose()), UNLOCK_WAIT).await;
    // What the program said is not shown: it may hold what it was given.
    if !r.ok() {
        bail!("{} did not keep the token: nothing was written anywhere else", keyring.name());
    }
    println!("Kept in {} for {host}. Write \"token\": \"keyring\" in notify.push to use it.", keyring.name());
    Ok(0)
}
