//! `login`, `logout`, `models` and `doctor`.

use std::path::PathBuf;

use anyhow::{Context as _, bail};
use ca_arena::signin::{PasswordSignIn, Step};
use ca_arena::{ArenaError, Capabilities, Feature, State};
use ca_core::Secret;
use ca_settings::Connection;
use ca_settings::connection::normalize_url;

use crate::app::App;
use crate::ui::{self, Ui};

pub struct LoginArgs {
    /// A provider of one's own instead of an Arena: anthropic, openai, deepseek, openrouter, mistral, ollama, or a
    /// name of one's own with `url` (any OpenAI-compatible API).
    pub provider: Option<String>,
    /// `openai` or `anthropic`, for a provider of one's own.
    pub kind: Option<String>,
    pub url: Option<String>,
    pub user: Option<String>,
    pub gateway: Option<String>,
    pub ca: Option<PathBuf>,
}

/// This machine's name, for the key a password sign-in makes ("Code Arena on NAME").
pub(crate) fn machine_name() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this machine".into())
}

/// `login --provider NAME`: a provider kept with the person's key (asked without showing it, or its variable's), its
/// models listed to check it. The standalone edition when there is no Arena; beside Arena's models when there is.
pub async fn login_provider(app: &App, name: &str, args: &LoginArgs) -> anyhow::Result<()> {
    let ui = app.ui;
    let known = ca_llm::providers::known(name);
    let mut entry = app.connection.providers.get(name).cloned().unwrap_or_default();
    if args.url.is_some() {
        entry.url = args.url.clone();
    }
    if args.kind.is_some() {
        entry.kind = args.kind.clone();
    }
    let dropped = crate::ide_account::providers::drop_bad_cache(&mut entry);
    // Its settings must hold before a key is asked for.
    let provider = ca_llm::providers::Provider::parse(name, &entry.settings())
        .map_err(|e| anyhow::anyhow!("{e} (known: anthropic, openai, deepseek, openrouter, mistral, ollama)"))?;
    let env_var = known.map(|k| k.key_env);
    let from_env = env_var.and_then(|v| app.settings.env().get(v).map(|k| (v, k.to_string())));
    let key = match &from_env {
        Some((var, k)) => {
            ui.say(&ui.dim(&format!("Using {var} from the environment: it is read at each run, never written down.")));
            Secret::new(k)
        }
        None => {
            let ask = match known {
                Some(k) => format!("{}'s API key (from {}; Enter for none): ", name, k.about),
                None => format!("{name}'s API key (Enter for none): "),
            };
            let typed = rpassword::prompt_password(ask)?;
            Secret::new(typed.trim())
        }
    };
    if key.is_empty() && name != "ollama" && !provider.url.starts_with("http://") {
        bail!("{name} needs a key: give it when asked, or set {}", env_var.unwrap_or("its key"));
    }
    let g = ca_llm::Gateway::standalone(vec![(provider.clone(), key.clone())], app.ca())?;
    let models = g.models().await.with_context(|| format!("{name} did not list its models with that key"))?;
    let mut conn = Connection::load(&app.paths.credentials_file(), &ca_settings::Env::default())?;
    entry.api_key = if from_env.is_some() || key.is_empty() { None } else { Some(key) };
    entry.key_from_env = false;
    entry.from_env = false;
    conn.providers.insert(name.to_string(), entry);
    conn.save(&app.paths.credentials_file())?;
    if let Some(w) = dropped {
        ui.say(&ui.yellow(&crate::ide_account::providers::dropped_cache(name, &w)));
    }
    let shown: Vec<&str> = models.iter().take(8).map(|m| m.id.as_str()).collect();
    ui.say(&format!(
        "{} {name}: {} models ({}{}).",
        ui.green("Kept"),
        models.len(),
        shown.join(", "),
        if models.len() > shown.len() { ", …" } else { "" }
    ));
    let edition = if conn.signed_in() {
        "beside Arena's models (where Arena's admins allow it)"
    } else {
        "the standalone edition: no Arena"
    };
    ui.say(&ui.dim(&format!("Its models are named {name}:MODEL, {edition}. Choose one with --model or /model.")));
    Ok(())
}

/// `logout --provider NAME`: the provider and its key forgotten here.
pub fn logout_provider(app: &App, name: &str) -> anyhow::Result<()> {
    let mut conn = Connection::load(&app.paths.credentials_file(), &ca_settings::Env::default())?;
    if conn.providers.remove(name).is_none() {
        app.ui.say(&format!("No provider {name} is kept here."));
        return Ok(());
    }
    conn.save(&app.paths.credentials_file())?;
    app.ui.say(&format!("{name} and its key are forgotten here."));
    Ok(())
}

/// The company's CA, copied into the config folder (`arena-ca.pem`): the copy is what Code Arena reads from then on.
fn keep_ca(app: &App, given: &std::path::Path) -> anyhow::Result<PathBuf> {
    let pem = std::fs::read(given).with_context(|| format!("the CA file {}", given.display()))?;
    let kept = app.paths.config.join("arena-ca.pem");
    std::fs::create_dir_all(&app.paths.config)?;
    std::fs::write(&kept, &pem)?;
    // It must be one: read as every request will read it.
    if let Err(e) = ca_net::client(Some(&kept)) {
        let _ = std::fs::remove_file(&kept);
        anyhow::bail!("the CA file {}: {e}", given.display());
    }
    Ok(kept)
}

pub async fn login(app: &App, args: LoginArgs) -> anyhow::Result<()> {
    let ui = app.ui;
    if let Some(name) = args.provider.clone() {
        return login_provider(app, &name, &args).await;
    }
    let url = match args.url.or_else(|| app.connection.url.clone()) {
        Some(u) => u,
        None => ui::ask_line("The Arena's address (https://…): ")?,
    };
    let url = normalize_url(&url)?;
    // A CA given now is kept as Code Arena's own copy, so moving or deleting the file given does not break it.
    let ca = match args.ca {
        Some(p) => Some(keep_ca(app, &p)?),
        None => app.connection.ca.clone(),
    };
    let mut conn = Connection {
        url: Some(url.clone()),
        gateway: args.gateway.or_else(|| app.connection.gateway.clone()),
        ca,
        // The person's own providers stay (those of the environment are not written).
        providers: app.connection.providers.clone(),
        ..Default::default()
    };

    let key = match &args.user {
        Some(user) => password_sign_in(&ui, &url, user, conn.ca.as_deref()).await?,
        None => {
            let typed = rpassword::prompt_password(
                "Your API key (Your account → API key; press Enter to sign in with a user name and password instead): ",
            )?;
            if typed.trim().is_empty() {
                let user = ui::ask_line("User name: ")?;
                if user.is_empty() {
                    bail!("no key and no user name: nothing to sign in with");
                }
                password_sign_in(&ui, &url, &user, conn.ca.as_deref()).await?
            } else {
                Secret::new(typed.trim())
            }
        }
    };
    conn.api_key = Some(key.clone());

    // The key is checked where it is used: the gateway first, then Arena itself.
    let Some(gw) = conn.gateway_url() else {
        bail!("{url} is an address, so its gateway cannot be guessed: give it with --gateway URL");
    };
    let gateway = ca_llm::Gateway::new(&gw, key.clone(), conn.ca.as_deref())?;
    let models = gateway.models().await.with_context(|| format!("checking the key with the gateway ({gw})"))?;
    let arena = ca_arena::ArenaClient::new(&url, Some(key.clone()), conn.ca.as_deref())?;
    let me = arena.me().await;
    if let Ok(me) = &me {
        conn.account = Some(me.display_name.clone().unwrap_or_else(|| me.user_name.clone()));
    }
    let tools = arena_tools(&conn, &key).await;
    conn.save(&app.paths.credentials_file())?;

    let who = conn.account.as_deref().map(|a| format!(" as {a}")).unwrap_or_default();
    ui.say(&format!("{} Signed in to {url}{who}.", ui.green("✓")));
    ui.say(&format!(
        "  {} models your key may use; {}",
        models.len(),
        match tools {
            Ok(n) => format!("{n} of Arena's tools."),
            Err(e) => format!("Arena's tools: {e}"),
        }
    ));
    if let Err(e) = me {
        ui.say(&ui.yellow(&format!("  Arena did not say whose the key is: {e}")));
    }
    ui.say(&ui.dim(&format!("  Kept in {} (readable by you only).", app.paths.credentials_file().display())));
    Ok(())
}

async fn password_sign_in(ui: &Ui, url: &str, user: &str, ca: Option<&std::path::Path>) -> anyhow::Result<Secret> {
    let s = PasswordSignIn::new(url, ca)?;
    let password = Secret::new(rpassword::prompt_password(format!("{user}'s password: "))?);
    if s.password(user, &password).await? == Step::SecondFactor {
        let code =
            Secret::new(rpassword::prompt_password("The code from your authenticator app (or a recovery code): ")?);
        s.code(&code).await?;
    }
    let machine = machine_name();
    let key = s.make_key(&machine).await?;
    ui.say(&ui.dim(&format!(
        "  Made the key \"{}\" for this machine (Your account → API keys lists it).",
        PasswordSignIn::key_name(&machine)
    )));
    Ok(key)
}

/// How many tools Arena's MCP endpoint lists.
async fn arena_tools(conn: &Connection, key: &Secret) -> Result<usize, String> {
    let url = conn.mcp_url().ok_or("no address")?;
    let mut m = ca_mcp::Client::new(&url, Some(key.clone()), conn.ca.as_deref()).map_err(|e| e.to_string())?;
    m.initialize().await.map_err(|e| e.to_string())?;
    m.list_tools().await.map(|t| t.len()).map_err(|e| e.to_string())
}

pub async fn logout(app: &App) -> anyhow::Result<()> {
    let ui = app.ui;
    if !app.connection.signed_in() {
        ui.say("Not signed in.");
        return Ok(());
    }
    // Arena revokes the key when it is one Code Arena made; the person's own main key stays theirs to replace.
    match app.arena()?.sign_out().await {
        Ok(()) => {}
        Err(ArenaError::Key(_)) => {}
        Err(e) => ui.say(
            &ui.yellow(&format!("Arena did not take the sign-out ({e}); the key is forgotten here all the same.")),
        ),
    }
    let mut conn = Connection::load(&app.paths.credentials_file(), &ca_settings::Env::default())?;
    conn.api_key = None;
    conn.account = None;
    conn.save(&app.paths.credentials_file())?;
    ui.say("Signed out: the key is forgotten here.");
    Ok(())
}

pub async fn models(app: &App) -> anyhow::Result<()> {
    let models = app.gateway()?.models().await?;
    let width = models.iter().map(|m| m.id.len()).max().unwrap_or(0);
    for m in &models {
        let window = match (m.context, m.max_output) {
            (Some(c), Some(o)) => format!("{} tokens, answers up to {}", ui::thousands(c), ui::thousands(o)),
            (Some(c), None) => format!("{} tokens", ui::thousands(c)),
            _ => "its window not said".into(),
        };
        let mut can = vec![];
        if m.vision {
            can.push("sees pictures");
        } else if !m.vision_unsaid {
            can.push("its list says it sees no pictures");
        }
        if !m.tools {
            can.push("no tools");
        }
        let can = if can.is_empty() { String::new() } else { format!(" ({})", can.join(", ")) };
        println!("{:<width$}  {}{}", m.id, app.ui.dim(&window), can);
    }
    if models.is_empty() {
        app.ui.say("The gateway lists no model for your key.");
    }
    Ok(())
}

fn state_words(ui: &Ui, s: &State) -> String {
    match s {
        State::On => ui.green("yes"),
        State::Denied(w) => ui.yellow(&format!("not yours to use: {w}")),
        State::Off(w) => ui.yellow(&format!("off here: {w}")),
        State::Absent => ui.dim("this Arena does not have it"),
        State::Unknown(w) => ui.red(&format!("unknown: {w}")),
    }
}

/// Keeps what a server answered, for the next start.
fn keep_capabilities(app: &App, arena: &ca_arena::ArenaClient, stamp: Option<String>, caps: &Capabilities) {
    let probed_at = u64::try_from(chrono::Utc::now().timestamp()).unwrap_or(0);
    ca_arena::Kept { url: arena.base().to_string(), probed_at, stamp, capabilities: caps.clone() }
        .write(&ca_arena::Kept::file(&app.paths.servers_dir(), arena.base()));
}

/// What decides, for this program, whether updates may come from GitHub.
fn update_policy(app: &App) -> crate::ide_update::Policy {
    crate::ide_update::Policy::of(&app.settings, crate::ide_update::own_exe().as_deref(), true)
}

/// `skill off|on NAME [--user]` and `skill list`: which skills are turned off (see `ca_agent::library::OFF_FILE`).
pub fn skill_switch(
    app: &App,
    cwd: Option<&std::path::Path>,
    action: &str,
    name: Option<&str>,
    user: bool,
) -> anyhow::Result<()> {
    let folder = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let project = folder.join(".code-arena");
    let sources = crate::session::library_sources(app, &folder);
    match (action, name) {
        ("list", _) => {
            for (label, dir) in [("this project", &project), ("yours", &app.paths.config)] {
                let off = ca_agent::library::off_names(&[ca_agent::library::Source {
                    label: label.into(),
                    dir: dir.clone(),
                }]);
                println!(
                    "{label}: {}",
                    if off.is_empty() { "none off".into() } else { off.into_iter().collect::<Vec<_>>().join(", ") }
                );
            }
            Ok(())
        }
        ("off" | "on", Some(n)) => {
            let known = ca_agent::library::load(&sources).skills.iter().any(|s| s.name == n)
                || ca_agent::library::off_names(&sources).contains(n);
            if !known {
                anyhow::bail!("no skill named {n} (code-arena doctor lists them)");
            }
            let dir = if user { app.paths.config.clone() } else { project };
            let off = action == "off";
            let changed = ca_agent::library::set_off(&dir, n, off)?;
            println!(
                "{n} is {} {}{}.",
                if off { "off" } else { "on" },
                if user { "for every project" } else { "for this project" },
                if changed { "" } else { " (as it was)" }
            );
            Ok(())
        }
        _ => anyhow::bail!("use: skill off NAME, skill on NAME or skill list (add --user for every project)"),
    }
}

pub async fn doctor(app: &App, cwd: Option<&std::path::Path>) -> anyhow::Result<()> {
    let folder = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    doctor_to(app, app.ui, &folder, &[], &mut |line| println!("{line}")).await
}

/// The tools a sub-agent may be given, but those of the MCP servers, which only the servers (or a running session)
/// know.
fn sub_agent_tools(app: &App, root: &std::path::Path) -> Vec<String> {
    // One of its own, never started: a session's browser is left as it is.
    let browser = std::sync::Arc::new(ca_tools::browser::Browsers::new(crate::session::browser_config(app, root)));
    ca_tools::builtin()
        .iter()
        .chain(&ca_tools::vm::all())
        .chain(&ca_tools::browser::tools(&browser, None))
        .map(|t| t.def().name)
        .filter(|n| n != "plan")
        .chain(SESSION_TOOLS.iter().map(|n| n.to_string()))
        // The native fetch goes to sub-agents where `tools.webFetch` offers it.
        .chain(
            ca_tools::web::offered(
                app.settings.string(&ca_settings::schema::WEB_FETCH).as_deref().unwrap_or("auto"),
                &[],
            )
            .then(|| ca_tools::web::NAME.to_string()),
        )
        .collect()
}

/// The session's other tools a sub-agent is given: those made with the session, which cannot be listed without one.
const SESSION_TOOLS: &[&str] = &[
    "read_result",
    "search_sessions",
    "session_search",
    "session_read",
    "skill",
    "remember",
    "recall",
    "remember_project",
    "search_history",
    "open_chat",
    "skill_save",
    "checklist_check",
    "arena_agents",
    "run_arena_agent",
    "project_plan",
    "project_goal",
    "project_task",
    "load_tools",
    // Where there is a screen.
    ca_tools::screen::NAME,
];

/// The folder's set-up, checked as a session started in `folder` would read it.
fn set_up(app: &App, folder: &std::path::Path, live: &[String]) -> anyhow::Result<ca_agent::validate::Report> {
    let ws = ca_workspace::Workspace::open(folder, &[])?;
    let agents = app.agents();
    let person = ca_agent::instructions::person_candidates(&app.paths.config, app.home.as_deref(), &agents);
    // Measured whole: a window's cut depends on the model.
    let mut read = ca_agent::instructions::read_all(&person, ws.root(), ws.cwd(), &agents, u64::MAX);
    let mut rules = ca_agent::validate::Report::default();
    read.extend(ca_agent::rules::check(ws.root(), &app.paths.config, &mut rules));
    let sources = crate::session::library_sources(app, ws.root());
    let mut tools = sub_agent_tools(app, ws.root());
    tools.extend_from_slice(live);
    let programs: Vec<String> = crate::session::persons_programs(app).0.into_iter().map(|p| p.name).collect();
    let mut report = ca_agent::validate::check_with(&sources, &tools, &programs, &read);
    report.rules = rules.rules;
    report.findings.extend(rules.findings);
    Ok(report)
}

/// Skills whose last recorded use is more than 60 days before `now`, which the usage file (`skills-usage.json`) knows
/// of; none is said when none is.
fn say_unused_skills(app: &App, ui: Ui, folder: &std::path::Path, now: i64, say: &mut (dyn FnMut(String) + Send)) {
    let library = ca_agent::library::load(&crate::session::library_sources(app, folder));
    let names: Vec<String> = library.skills.iter().map(|k| k.name.clone()).collect();
    let lines = ca_agent::skill_record::unused_lines(&app.paths.data, &names, now);
    if lines.is_empty() {
        return;
    }
    say(format!("\n{}", ui.bold("Skills not used for 60 days (skills-usage.json)")));
    for l in lines {
        say(format!("  {l}"));
    }
}

/// The provider apps that can be a chat's source: where each is, its version, whether the person is signed in inside
/// it (where the app says), and whether the person turned it on. Their files are never read.
async fn say_apps(app: &App, ui: Ui, path: Option<&std::ffi::OsStr>, say: &mut (dyn FnMut(String) + Send)) {
    let on = ca_agent::apps::Apps::from_names(
        &app.settings
            .persons(&ca_settings::schema::APPS_ENABLED)
            .as_array()
            .map_or_else(Vec::new, |a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()),
    );
    let env = ca_agent::apps::own_env();
    let found = ca_agent::apps::probe::probe(path, &env, ca_agent::apps::probe::WAIT).await;
    say(format!("\n{}", ui.bold("Provider apps (you sign in inside each; Code Arena never sees it)")));
    for f in &found {
        say(format!("  {}", ca_agent::apps::probe::line(f, on.enabled.contains(&f.kind))));
    }
    let (programs, wrong) = crate::session::persons_programs(app);
    if programs.is_empty() && wrong.is_empty() {
        return;
    }
    say(format!("\n{}", ui.bold("Your own programs for sub-agents (apps.acp; not started, and not checked, here)")));
    for p in &programs {
        say(format!("  {}", ca_agent::apps::probe::program_line(p, path)));
    }
    for w in &wrong {
        say(format!("  {}", ui.yellow(w)));
    }
}

/// What `doctor` finds, each line given to `say` as it is found. `folder` is the one whose set-up is checked, and
/// `live` the tools a running session has (none from the command line).
pub async fn doctor_to(
    app: &App,
    ui: Ui,
    folder: &std::path::Path,
    live: &[String],
    say: &mut (dyn FnMut(String) + Send),
) -> anyhow::Result<()> {
    say(ui.bold(&format!("{} {}", ca_core::PRODUCT, ca_core::VERSION)));
    say(format!("  settings  {}", app.paths.config.display()));
    say(format!("  data      {}", app.paths.data.display()));
    say(format!("  edition   {}", app.edition().name()));
    say(format!("  install   {}", crate::installed::current().describe()));
    for line in crate::desktop::stale_said() {
        say(format!("  {}", ui.yellow(&line)));
    }
    for (n, line) in crate::ide_update::auto::status(&app.settings, &app.paths.data).into_iter().enumerate() {
        say(format!("  {}{line}", if n == 0 { "by itself " } else { "          " }));
    }
    say(format!("\n{}", ui.bold("This folder's set-up (skills, sub-agents, commands, instructions)")));
    say(format!("  {}", folder.display()));
    match set_up(app, folder, live) {
        Ok(r) => {
            for line in r.text().lines() {
                let line = if line.starts_with("error") {
                    ui.red(line)
                } else if line.starts_with("warning") {
                    ui.yellow(line)
                } else {
                    line.to_string()
                };
                say(format!("  {line}"));
            }
        }
        Err(e) => say(format!("  {}", ui.red(&format!("could not be checked: {e}")))),
    }
    say_unused_skills(app, ui, folder, ca_agent::library::system_clock(), say);
    let c = &app.connection;
    let providers = app.providers();
    if !providers.is_empty() {
        say(format!("\n{}", ui.bold("Your providers")));
        for (p, _) in &providers {
            let key = providers.iter().find(|x| x.0.name == p.name).map(|x| x.1.clone()).unwrap_or_default();
            let one = ca_llm::Gateway::standalone(vec![(p.clone(), key)], app.ca())?;
            match one.models().await {
                Ok(m) => say(format!("  {:<10}{} ({} models)", p.name, p.url, m.len())),
                Err(e) => say(format!("  {:<10}{}", p.name, ui.red(&e.to_string()))),
            }
        }
    }
    say(format!("\n  {}", crate::agent_servers::found(app, folder)));
    say(format!("  {}", crate::agent_debugger::found(app, folder)));
    say(format!("  {}", crate::schedules::timer::Timer::here(dirs::home_dir().as_deref()).found()));
    let (missed, backup) = crate::backup::timed::found(&app.paths, chrono::Utc::now().timestamp());
    say(format!("  {}", if missed { ui.yellow(&backup) } else { backup }));
    say_apps(app, ui, std::env::var_os("PATH").as_deref(), say).await;
    let Some(url) = &c.url else {
        say(format!(
            "\n  updates   Not signed in to an Arena. {}",
            crate::ide_update::fallback_said(&update_policy(app))
        ));
        say(format!("  release   {}", crate::ide_update::key_said()));
        if providers.is_empty() {
            say(
                "\nNothing to ask a model of yet: code-arena login --url https://YOUR-ARENA (the managed edition), or code-arena login --provider NAME (standalone: your own key)."
            .into());
        } else {
            say(format!(
                "\n{}",
                ui.dim("Standalone: what needs Farzan Arena (chats on the web, its memory, skills, checklists, projects, its tools) is off. code-arena login --url https://YOUR-ARENA turns it on.")
            ));
        }
        return Ok(());
    };
    say(format!("\n{}", ui.bold("Arena")));
    say(format!("  address   {url}"));
    say(format!("  gateway   {}", c.gateway_url().unwrap_or_else(|| "(none: give one with login --gateway)".into())));
    say(format!("  tools     {}", c.mcp_url().unwrap_or_default()));
    if let Some(ca) = &c.ca {
        say(format!("  CA        {}", ca.display()));
    }
    let arena = match app.arena() {
        Ok(a) => a,
        Err(e) => {
            say(format!("\n{}", ui.red(&format_chain(&e))));
            return Ok(());
        }
    };
    match arena.info().await {
        Ok(info) => {
            crate::core_intel::keep(app, &crate::core_intel::published(&info));
            say(format!(
                "  server    {} {}",
                info.name.unwrap_or_else(|| "Arena".into()),
                info.version
                    .map(|v| format!("(says it is {v}; features are read from its answers, not this)"))
                    .unwrap_or_default()
            ));
        }
        Err(e) => say(format!("  server    {}", ui.red(&e.to_string()))),
    }
    let core = crate::core_intel::address(app);
    let at_arena = match crate::core_intel::at_arena(app, &core).await {
        Some(Ok(said)) => format!("; {said}"),
        Some(Err(why)) => format!("; {}", ui.yellow(&why)),
        None => String::new(),
    };
    say(format!("  core      {}{at_arena}", crate::core_intel::said(&core)));
    if let Some(said) = crate::core_intel::ignored(&core) {
        say(format!("  {}", ui.yellow(&said)));
    }
    if !c.signed_in() {
        say("\nNo API key: code-arena login".into());
        return Ok(());
    }
    match arena.me().await {
        Ok(me) => {
            say(format!(
                "  account   {}{}",
                me.display_name.unwrap_or(me.user_name),
                if me.denied.is_empty() { String::new() } else { format!(" (denied: {})", me.denied.join(", ")) }
            ));
        }
        Err(e) => say(format!("  account   {}", ui.red(&e.to_string()))),
    }
    match app.gateway()?.models().await {
        Ok(m) => say(format!("  models    {}", m.len())),
        Err(e) => say(format!("  models    {}", ui.red(&e.to_string()))),
    }
    match arena_tools(c, c.api_key.as_ref().unwrap_or(&Secret::default())).await {
        Ok(n) => say(format!("  MCP       {n} of Arena's tools")),
        Err(e) => say(format!("  MCP       {}", ui.yellow(&e))),
    }
    {
        let project = ca_memory::keys::project_key(&ca_memory::project::root(folder));
        let said =
            tokio::time::timeout(std::time::Duration::from_secs(10), crate::company::doctor(app, &arena, &project))
                .await;
        match said {
            Ok(lines) => lines.into_iter().for_each(&mut *say),
            Err(_) => say("  company   Arena did not answer in time".into()),
        }
    }
    // The IDE's Check for Updates asks the same, and says the same; GitHub is not asked here, only named.
    let current = ca_core::VERSION;
    match tokio::time::timeout(std::time::Duration::from_secs(10), arena.builds()).await {
        Ok(Ok(b)) => say(format!(
            "  updates   {}",
            crate::ide_update::offered(&b, arena.base(), current, &crate::ide_update::rid())
        )),
        Ok(Err(e)) if ca_arena::downloads::serves_none(&e) => {
            let none = crate::ide_update::serves_none(arena.base(), current);
            say(format!("  updates   {} {}", ui.yellow(&none), crate::ide_update::fallback_said(&update_policy(app))))
        }
        Ok(Err(e)) => say(format!("  updates   {}", ui.red(&e.to_string()))),
        Err(_) => say(format!("  updates   {}", ui.red("Arena did not answer in time"))),
    }
    // Asked here whatever GitHub says: what the mirror holds is what it would give when GitHub cannot.
    say(format!("  mirror    {}", crate::ide_update::mirror_said(arena.base(), app.ca(), &update_policy(app)).await));
    say(format!("  release   {}", crate::ide_update::key_said()));
    say(format!("\n{}", ui.bold("What this Arena has")));
    let stamp = arena.settings_stamp().await;
    match arena.capabilities().await {
        Ok(caps) => {
            for f in Feature::ALL {
                say(format!("  {:<22}{}", f.name(), state_words(&ui, &caps.state(*f))));
            }
            keep_capabilities(app, &arena, stamp, &caps);
        }
        Err(e) => say(format!("  {}", ui.red(&e.to_string()))),
    }
    Ok(())
}

fn format_chain(e: &anyhow::Error) -> String {
    e.chain().map(|c| c.to_string()).collect::<Vec<_>>().join(": ")
}
