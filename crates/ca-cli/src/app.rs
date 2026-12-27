//! What every command starts from: the folders, the environment, the settings and the Arena connection.

use std::path::PathBuf;

use anyhow::{Context as _, bail};
use ca_core::Paths;
use ca_settings::{Connection, Env, Settings};

use crate::remote_way::{To, Way, way_to};
use crate::ui::Ui;

/// Said on a host whose window's computer is not to be asked.
const NOT_FROM_HERE: &str =
    "this host does not ask through your window's computer: choose it under Model for This Host";

#[derive(Clone)]
pub struct App {
    pub paths: Paths,
    pub settings: Settings,
    pub connection: Connection,
    pub ui: Ui,
    /// The person's home, unless `CODE_ARENA_HOME` keeps everything in one folder.
    pub home: Option<PathBuf>,
}

/// This person's folders, with nothing else read.
pub fn paths() -> Paths {
    let env = Env::from_process();
    let var = |name: &str| env.get(name).map(PathBuf::from);
    Paths::resolve(var("CODE_ARENA_HOME"), var("XDG_CONFIG_HOME"), var("XDG_DATA_HOME"))
}

impl App {
    /// `project_settings`: the project's `.code-arena/settings.json`, when there is a project.
    pub fn load(project_settings: Option<PathBuf>) -> anyhow::Result<Self> {
        let env = Env::from_process();
        let paths = paths();
        let settings = Settings::load(&paths.settings_file(), project_settings.as_deref(), env.clone());
        // Edited by hand too: a copy of what reads well stands in for it on the day it does not.
        ca_settings::settings::keep_good(&paths.settings_file());
        let mut connection = Connection::load(&paths.credentials_file(), &env).context("the Arena connection")?;
        // A window on another computer may have sent its Arena key for this run (`ide --stdio`).
        crate::remote_face::forwarded_key(&mut connection);
        let ui = Ui::new(settings.bool(&ca_settings::schema::COLOR), env.get("NO_COLOR").is_some());
        for p in &settings.problems {
            ui.say(&ui.yellow(&format!("{}: {}", crate::ide_files::person_path(&p.file), p.message)));
        }
        let home = if env.get("CODE_ARENA_HOME").is_some() { None } else { dirs::home_dir() };
        Ok(App { paths, settings, connection, ui, home })
    }

    /// What the agent's commands never see of Code Arena's: its own settings and data folders, and the paths named in
    /// `CODE_ARENA_SANDBOX_HIDE` (written as `PATH` is; only whole ones count). The variable only ever hides more: a
    /// run with a home of its own (the quality gate's) names the person's real folders there. So is the socket of a
    /// container engine that `DOCKER_HOST` or `CONTAINER_HOST` names, whatever its name.
    pub fn private_paths(&self) -> Vec<PathBuf> {
        let mut out = vec![self.paths.config.clone(), self.paths.data.clone()];
        if let Some(more) = self.settings.env().get("CODE_ARENA_SANDBOX_HIDE") {
            out.extend(std::env::split_paths(&more).filter(|p| p.is_absolute()));
        }
        out.extend(
            self.engines()
                .filter_map(|e| e.strip_prefix("unix://"))
                .map(PathBuf::from)
                // Never a folder: hiding one would take away all that is in it.
                .filter(|p| p.is_absolute() && p.file_name().is_some() && !p.is_dir()),
        );
        out
    }

    /// The address of a container engine that `DOCKER_HOST` or `CONTAINER_HOST` names, without a name and password in it.
    pub fn engine_address(&self) -> Option<String> {
        let mut at = self.engines().filter_map(|e| e.split_once("://"));
        let (how, at) = at.find(|(how, _)| ["tcp", "http", "https"].contains(how))?;
        Some(format!("{how}://{}", at.rsplit('@').next().unwrap_or(at)))
    }

    fn engines(&self) -> impl Iterator<Item = &str> {
        ["DOCKER_HOST", "CONTAINER_HOST"].into_iter().filter_map(|v| self.settings.env().get(v)).map(|e| e.trim())
    }

    /// The other agents whose files are read too (`compat.agents`).
    pub fn agents(&self) -> ca_core::compat::Agents {
        ca_core::compat::Agents::new(&self.settings.strings(&ca_settings::schema::COMPAT_AGENTS))
    }

    /// The agents the person named, whatever a project's settings say: only theirs may run anything of the home's.
    pub fn persons_agents(&self) -> ca_core::compat::Agents {
        let names: Vec<String> =
            serde_json::from_value(self.settings.persons(&ca_settings::schema::COMPAT_AGENTS)).unwrap_or_default();
        ca_core::compat::Agents::new(&names)
    }

    pub fn ca(&self) -> Option<&std::path::Path> {
        self.connection.ca.as_deref()
    }

    pub fn arena(&self) -> anyhow::Result<ca_arena::ArenaClient> {
        let Some(url) = &self.connection.url else {
            bail!("not signed in: run code-arena login --url https://YOUR-ARENA")
        };
        let key = self.connection.api_key.clone();
        Ok(match way_to(To::Arena) {
            Way::Straight => ca_arena::ArenaClient::new(url, key, self.ca())?,
            // Its own name stays what its chats and pages go by.
            Way::Door(d) => ca_arena::ArenaClient::with_client(url, Some(d.key), d.client).asked_at(&d.url),
            Way::Shut => bail!("{NOT_FROM_HERE}"),
        })
    }

    pub fn edition(&self) -> ca_settings::Edition {
        self.connection.edition()
    }

    /// The person's providers that can be asked, each with its key; one whose settings do not hold is said.
    pub fn providers(&self) -> Vec<(ca_llm::providers::Provider, ca_core::Secret)> {
        let mut out = Vec::new();
        for (name, entry) in self.connection.usable_providers() {
            let settings = crate::remote_way::there::whole(name, entry.settings());
            match ca_llm::providers::Provider::parse(name, &settings) {
                Ok(p) => out.push((p, entry.api_key.clone().unwrap_or_default())),
                Err(e) => self.ui.say(&self.ui.yellow(&format!("The provider {e}: left out."))),
            }
        }
        out
    }

    /// The models: Arena's gateway (managed, with the person's providers beside it) or the providers alone
    /// (standalone).
    pub fn gateway(&self) -> anyhow::Result<ca_llm::Gateway> {
        let mut g = self.arena_or_providers()?;
        g.usage_log = self.usage_log();
        g.remember_reached(self.paths.data.join("reached-servers"));
        g.set_stall(std::time::Duration::from_secs(
            self.settings.integer(&ca_settings::schema::STALL_TIMEOUT).max(0) as u64
        ));
        let wait = self.settings.integer(&ca_settings::schema::OUTAGE_WAIT).max(0) as u64;
        g.unattended_wait = std::time::Duration::from_secs(wait);
        match ca_llm::route::Router::parse(&self.settings.value(&ca_settings::schema::ROUTES)) {
            Ok(r) => {
                for s in r.skipped() {
                    self.ui.say(&self.ui.yellow(s));
                }
                g.router = r;
            }
            Err(e) => self.ui.say(&self.ui.yellow(&format!("{e}: no routes used."))),
        }
        let (prices, wrong) = crate::cost::prices(&self.settings);
        for w in wrong {
            self.ui.say(&self.ui.yellow(&w));
        }
        g.meter = ca_llm::money::Meter::new(prices);
        Ok(g)
    }

    /// Where each request's counts are appended (`CODE_ARENA_USAGE_LOG`), when it is set.
    pub fn usage_log(&self) -> Option<std::path::PathBuf> {
        self.settings.env().get(ca_settings::env::USAGE_LOG).filter(|p| !p.is_empty()).map(std::path::PathBuf::from)
    }

    fn arena_or_providers(&self) -> anyhow::Result<ca_llm::Gateway> {
        match self.edition() {
            ca_settings::Edition::Standalone => {
                // Through the window's computer: the door says of Arena's models that there are none.
                if let Some(d) = crate::remote_way::there::no_arena() {
                    let mut g = ca_llm::Gateway::with_client(&d.url, d.key, d.client);
                    g.set_providers(self.providers());
                    return Ok(g);
                }
                return Ok(ca_llm::Gateway::standalone(self.providers(), self.ca())?);
            }
            ca_settings::Edition::None => bail!(
                "nothing to ask a model of yet: code-arena login --url https://YOUR-ARENA (Farzan Arena, the managed edition), or code-arena login --provider NAME (your own key: anthropic, openai, deepseek, openrouter, mistral, ollama, or any OpenAI-compatible API with --url)"
            ),
            ca_settings::Edition::Managed => {}
        }
        let Some(gw) = self.connection.gateway_url() else {
            bail!(
                "this Arena is reached by an address, so its gateway cannot be guessed: give it with code-arena login --gateway URL (or ARENA_GATEWAY_URL)"
            );
        };
        let key = self.connection.api_key.clone().unwrap_or_default();
        let mut g = match way_to(To::Gateway) {
            Way::Straight => ca_llm::Gateway::new(&gw, key, self.ca())?,
            Way::Door(d) => ca_llm::Gateway::with_client(&d.url, d.key, d.client),
            Way::Shut => bail!("{NOT_FROM_HERE}"),
        };
        g.set_providers(self.providers());
        Ok(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gateway_is_given_ten_minutes_of_outage_for_unattended_runs_and_none_for_a_chat() {
        let dir = tempfile::tempdir().expect("temp");
        let mut connection = Connection::default();
        connection.providers.insert(
            "gpu".into(),
            ca_settings::connection::ProviderEntry { url: Some("http://gpu:8000".into()), ..Default::default() },
        );
        let app = App {
            paths: Paths::resolve(Some(dir.path().to_path_buf()), None, None),
            settings: Settings::defaults(Env::default()),
            connection,
            ui: Ui::new(false, true),
            home: None,
        };
        let mut g = app.gateway().expect("gateway");
        assert_eq!(g.outage_wait, std::time::Duration::ZERO);
        g.unattended();
        assert_eq!(g.outage_wait, std::time::Duration::from_secs(3600));
        // A chat that goes on gets the wait too, and is still one a person answers in.
        let mut chat = app.gateway().expect("gateway");
        chat.goes_on();
        assert_eq!(chat.outage_wait, std::time::Duration::from_secs(3600));
        assert!(!chat.is_unattended());
    }

    #[test]
    fn a_container_engine_the_environment_names_is_hidden_or_said() {
        let app = |docker: &str, podman: &str| App {
            paths: Paths::resolve(Some("/home/me/arena".into()), None, None),
            settings: Settings::defaults(Env::from_pairs([("DOCKER_HOST", docker), ("CONTAINER_HOST", podman)])),
            connection: Connection::default(),
            ui: Ui::new(false, true),
            home: None,
        };
        let a = app("unix:///srv/engine/api", "tcp://me:pw@10.0.0.5:2375");
        // A socket's path as a Unix writes it, which is none on Windows (where there is no sandbox to hide it from).
        if cfg!(unix) {
            assert_eq!(a.private_paths().len(), 3);
            assert_eq!(a.private_paths()[2], PathBuf::from("/srv/engine/api"));
        }
        assert_eq!(a.engine_address().as_deref(), Some("tcp://10.0.0.5:2375"));
        for none in ["", "unix://", "unix:///", "unix://engine/api", "ssh://me@host", "npipe:////./pipe/docker_engine"]
        {
            let a = app(none, "");
            assert_eq!((a.private_paths().len(), a.engine_address()), (2, None), "{none}");
        }
        // A folder named so is not hidden with all that is in it.
        let folder = tempfile::tempdir().expect("temp");
        let a = app(&format!("unix://{}", folder.path().display()), "");
        assert_eq!(a.private_paths().len(), 2);
        let a = app(&format!("unix://{}", folder.path().join("engine").display()), "");
        assert_eq!(a.private_paths().len(), 3);
        // Taken from the process with the others Code Arena reads.
        for v in ["DOCKER_HOST", "CONTAINER_HOST"] {
            assert!(ca_settings::env::CONNECTION_VARS.iter().any(|(n, _)| *n == v), "{v}");
        }
    }

    #[test]
    fn the_usage_log_is_named_by_its_variable_read_with_the_others() {
        let dir = tempfile::tempdir().expect("temp");
        let log = dir.path().join("usage.jsonl");
        let app = |env: Env| {
            let mut connection = Connection::default();
            connection.providers.insert(
                "gpu".into(),
                ca_settings::connection::ProviderEntry { url: Some("http://gpu:8000".into()), ..Default::default() },
            );
            App {
                paths: Paths::resolve(Some(dir.path().to_path_buf()), None, None),
                settings: Settings::defaults(env),
                connection,
                ui: Ui::new(false, true),
                home: None,
            }
        };
        let named = app(Env::from_pairs([(ca_settings::env::USAGE_LOG, log.to_str().expect("path"))]));
        assert_eq!(named.gateway().expect("gateway").usage_log, Some(log.clone()));
        assert_eq!(app(Env::from_pairs([(ca_settings::env::USAGE_LOG, "")])).gateway().expect("g").usage_log, None);
        assert_eq!(app(Env::default()).gateway().expect("g").usage_log, None);
        // Taken from the process with the others Code Arena reads.
        assert!(ca_settings::env::CONNECTION_VARS.iter().any(|(n, _)| *n == ca_settings::env::USAGE_LOG));
    }
}
