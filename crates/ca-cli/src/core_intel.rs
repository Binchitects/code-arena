//! Where Core Intel's tools are. Arena says it (`GET /api/info`, `coreIntelUrl`); what it last said is kept in the data
//! folder, so that a start does not wait for it. The rules of which address is used are [`Connection::core_intel`].

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_arena::types::Info;
use ca_mcp::McpError;
use ca_net::NetError;
use ca_net::at_arena::AtArena;
use ca_settings::Connection;
use ca_settings::connection::{CoreIntel, CoreIntelFrom, Published};
use ca_settings::schema;
use serde::{Deserialize, Serialize};

use crate::app::App;

/// The longest a start waits for Arena to say it, with nothing kept.
const WAIT: Duration = Duration::from_millis(1500);

const FILE: &str = "core-intel.json";

#[derive(Serialize, Deserialize)]
struct Kept {
    /// The Arena that said it.
    arena: String,
    said: Published,
}

/// What `info` says of it.
pub fn published(info: &Info) -> Published {
    match &info.core_intel_url {
        None => Published::Unknown,
        Some(Some(u)) if !u.trim().is_empty() => Published::Address(u.trim().to_string()),
        Some(_) => Published::Off,
    }
}

/// What this Arena last said, if it ever answered.
fn kept(app: &App) -> Option<Published> {
    kept_in(&app.paths.data, app.connection.url.as_ref())
}

fn kept_in(data: &Path, arena: Option<&String>) -> Option<Published> {
    let text = std::fs::read_to_string(data.join(FILE)).ok()?;
    let k: Kept = serde_json::from_str(&text).ok()?;
    (Some(&k.arena) == arena).then_some(k.said)
}

/// Keeps what Arena said for the next start. A folder that cannot be written only means it is asked again.
pub fn keep(app: &App, said: &Published) {
    let Some(arena) = app.connection.url.clone() else { return };
    write(&app.paths.data.join(FILE), arena, said.clone());
}

/// The same for what a host asked of this computer's Arena (`remote_way::exit`).
pub fn keep_for(data: &Path, arena: Option<&str>, info: &Info) {
    if let Some(arena) = arena {
        write(&data.join(FILE), arena.to_string(), published(info));
    }
}

fn write(file: &std::path::Path, arena: String, said: Published) {
    let Ok(text) = serde_json::to_string(&Kept { arena, said }) else { return };
    let _ = crate::servers::write_private(file, &text);
}

/// Before a session's servers are made: with nothing kept, Arena is asked, for [`WAIT`] at most; else the kept answer
/// serves and Arena is asked again beside the session.
pub async fn learn(app: &App) {
    let c = &app.connection;
    if c.core_intel_url.is_some()
        || !c.signed_in()
        || !app.settings.bool(&schema::CORE_INTEL_TOOLS)
        || crate::bench::on()
    {
        return;
    }
    let (Ok(arena), Some(url)) = (app.arena(), c.url.clone()) else { return };
    let file = app.paths.data.join(FILE);
    let ask = async move {
        if let Ok(info) = arena.info().await {
            write(&file, url, published(&info));
        }
    };
    if kept(app).is_some() {
        tokio::spawn(ask);
    } else {
        let _ = tokio::time::timeout(WAIT, ask).await;
    }
}

/// The address in use, by what is kept.
pub fn address(app: &App) -> CoreIntel {
    app.connection.core_intel(&kept(app).unwrap_or_default())
}

/// The same for a connection alone, by what is kept in the data folder `data`.
pub fn address_of(c: &Connection, data: Option<&Path>) -> CoreIntel {
    c.core_intel(&data.and_then(|d| kept_in(d, c.url.as_ref())).unwrap_or_default())
}

/// Said when Arena's published address was not taken.
pub fn ignored(found: &CoreIntel) -> Option<String> {
    let shown = found.ignored.as_deref()?;
    let instead = found.url.as_deref().map(|u| format!(" {u} is used instead.")).unwrap_or_default();
    Some(format!(
        "Arena gives {shown} for Core Intel, which is not over https on Arena's own host: your key is not sent there.\
         {instead}"
    ))
}

/// `doctor`'s line: the address and where it came from.
pub fn said(found: &CoreIntel) -> String {
    match (&found.url, found.from) {
        (Some(u), CoreIntelFrom::Person) => format!("{u} (as you set it: ARENA_CORE_INTEL_URL or credentials.json)"),
        (Some(u), CoreIntelFrom::Arena) => format!("{u} (as Arena gives it)"),
        (Some(u), CoreIntelFrom::Guess) => format!("{u} (guessed from Arena's address: Arena gave none that is used)"),
        (None, CoreIntelFrom::Arena) => "off (Arena says so)".into(),
        (None, _) => "none (Arena gave none, and none is guessed for an address or localhost)".into(),
    }
}

/// Core Intel's address where this computer may not know its name and know Arena's: it is then reached at Arena's own
/// address ([`ca_net::at_arena`]), and said to be.
#[derive(Clone)]
pub struct Elsewhere {
    at: AtArena,
    /// What the log was last told of it: tries that end the same are told once.
    logged: Arc<Mutex<String>>,
}

impl Elsewhere {
    /// None for an address that is only ever used as it is: the person's own, one over http, Arena's own host.
    pub fn of(c: &Connection, found: &CoreIntel) -> Option<Self> {
        let (name, arena) = c.core_intel_at_arena(found)?;
        Some(Elsewhere { at: AtArena::new(&name, &arena)?, logged: Arc::default() })
    }

    /// The client its connections are made with, which is nobody else's.
    pub fn client(&self, ca: Option<&Path>) -> Result<reqwest::Client, NetError> {
        self.at.client(ca)
    }

    /// Said while it is reached at Arena's address.
    pub fn said(&self) -> Option<String> {
        self.at.used().then(|| {
            format!(
                "this computer does not know the name {}: Core Intel is reached at Arena's own address",
                self.at.name()
            )
        })
    }

    /// What a try to connect gave: when one at Arena's address failed, the error says both that and the name nobody
    /// here knows. It is one of a server out of reach, whatever answered there, so it is tried again as one is.
    /// `shown`: a text without what may be secret in it, for the log.
    pub fn tried<T>(&self, r: Result<T, McpError>, shown: impl Fn(&str) -> String) -> Result<T, McpError> {
        let Some(said) = self.said() else {
            self.log(String::new());
            return r;
        };
        match r {
            Ok(t) => {
                self.log(said);
                Ok(t)
            }
            Err(e) => {
                let why = format!(
                    "this computer does not know the name {}, and the try at Arena's own address failed: {}",
                    self.at.name(),
                    why(&e)
                );
                self.log(shown(&why));
                Err(McpError::Net(NetError::Other(why)))
            }
        }
    }

    fn log(&self, said: String) {
        let Ok(mut last) = self.logged.lock() else { return };
        if *last != said {
            if !said.is_empty() {
                crate::log::line(&format!("Core Intel: {said}"));
            }
            *last = said;
        }
    }

    /// The same, its names looked up by a test's stand-in.
    #[cfg(test)]
    pub fn looked_up_by(mut self, look_up: ca_net::at_arena::LookUp) -> Self {
        self.at = self.at.looked_up_by(look_up);
        self
    }
}

/// What went wrong at Arena's address, in words that do not send the person after the wrong thing: what answers there
/// may not be Core Intel at all.
fn why(e: &McpError) -> String {
    match e {
        McpError::Net(NetError::Certificate { .. }) => {
            "the certificate there is not for that name, or not trusted (the company's CA is given with --ca or \
             ARENA_CA_CERT)"
                .into()
        }
        McpError::NotThere { .. } => "what answers there has no such MCP endpoint (404)".into(),
        McpError::Timeout(s) => format!("no answer for {s} s"),
        e => e.to_string(),
    }
}

/// The longest `doctor` waits for Core Intel at Arena's address.
const TRY: Duration = Duration::from_secs(30);

/// What `doctor` adds to Core Intel's line where this computer does not know its name and knows Arena's: it is
/// connected to as a session would be, and what came of it said (`Err`: it failed). Nothing where the name is known.
pub async fn at_arena(app: &App, found: &CoreIntel) -> Option<Result<String, String>> {
    let c = &app.connection;
    if !c.signed_in() || !app.settings.bool(&schema::CORE_INTEL_TOOLS) {
        return None;
    }
    connected(&Elsewhere::of(c, found)?, c, found.url.as_deref()?).await
}

/// As [`at_arena`], for an address and where it may be.
pub(crate) async fn connected(e: &Elsewhere, c: &Connection, url: &str) -> Option<Result<String, String>> {
    // One limit for the look-ups and the connection: a name's look-up that hangs holds `doctor` no longer.
    let until = tokio::time::Instant::now() + TRY;
    if !tokio::time::timeout_at(until, e.at.needed()).await.unwrap_or(false) {
        return None;
    }
    let listed = async {
        let mut m = ca_mcp::Client::http_by(e.client(c.ca.as_deref())?, url, c.api_key.clone(), vec![], None);
        m.initialize().await?;
        let tools = m.list_tools().await?.len();
        m.close().await;
        Ok(tools)
    };
    let r = tokio::time::timeout_at(until, listed).await.unwrap_or(Err(McpError::Timeout(TRY.as_secs())));
    let shown = |text: &str| {
        let text = crate::servers::plain_error(Some(url), text);
        // What answers there may repeat what it was sent.
        match c.api_key.as_ref().filter(|k| !k.is_empty()) {
            Some(k) => text.replace(k.expose(), "…"),
            None => text,
        }
    };
    let r = e.tried(r, shown);
    // Nothing of it when it was not at Arena's address after all (a proxy looks the name up itself).
    let said = e.said()?;
    Some(match r {
        Ok(n) => Ok(format!("{said} ({n} tools)")),
        Err(e) => Err(shown(&e.to_string())),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ca_core::Secret;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::servers::Spec;

    fn app(dir: &std::path::Path, url: &str, set: Option<&str>) -> App {
        App {
            paths: ca_core::Paths::under(dir),
            settings: ca_settings::Settings::load(&dir.join("none.json"), None, ca_settings::Env::default()),
            connection: ca_settings::Connection {
                url: Some(url.into()),
                api_key: Some(Secret::new("sk-test")),
                core_intel_url: set.map(str::to_string),
                ..Default::default()
            },
            ui: crate::ui::Ui::new(false, true),
            home: None,
        }
    }

    async fn arena(answer: ResponseTemplate, times: u64) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/api/info")).respond_with(answer).expect(times).mount(&server).await;
        server
    }

    fn says(body: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(body)
    }

    /// The address of the session's Core Intel server, and what was said about it.
    fn session(app: &App) -> (Option<String>, Vec<String>) {
        let (servers, notes) = crate::servers::configured(app, &[], Default::default());
        let url = servers.into_iter().find(|s| s.name == "core-intel").map(|s| match s.spec {
            Spec::Http { url, .. } => url,
            _ => panic!("not over HTTP"),
        });
        (url, notes)
    }

    #[tokio::test]
    async fn the_session_connects_where_arena_says_and_keeps_it_for_the_next_start() {
        let d = tempfile::tempdir().expect("temp");
        let server = MockServer::start().await;
        let at = format!("{}/argus/mcp", server.uri());
        Mock::given(path("/api/info")).respond_with(says(json!({"coreIntelUrl": at}))).mount(&server).await;
        let a = app(d.path(), &server.uri(), None);
        learn(&a).await;
        assert_eq!(session(&a), (Some(at.clone()), Vec::new()));
        // Arena is gone: the kept answer serves, at once.
        server.reset().await;
        let began = Instant::now();
        learn(&a).await;
        assert!(began.elapsed() < WAIT);
        assert_eq!(session(&a).0, Some(at));
        // Another Arena's answer is not this one's.
        assert_eq!(kept(&app(d.path(), "https://other.example.test", None)), None);
    }

    #[tokio::test]
    async fn an_arena_with_core_intel_off_gets_no_server() {
        let d = tempfile::tempdir().expect("temp");
        let server = arena(says(json!({"coreIntelUrl": null})), 1).await;
        let a = app(d.path(), &server.uri(), None);
        learn(&a).await;
        assert_eq!(session(&a), (None, Vec::new()));
        assert_eq!(said(&address(&a)), "off (Arena says so)");
    }

    #[tokio::test]
    async fn an_address_on_another_host_is_left_and_said() {
        let d = tempfile::tempdir().expect("temp");
        let server = arena(says(json!({"coreIntelUrl": "https://core.evil.test/mcp"})), 1).await;
        let a = app(d.path(), &server.uri(), None);
        learn(&a).await;
        let (url, notes) = session(&a);
        assert_eq!(url, None, "no guess for an address");
        assert!(notes.iter().any(|n| n.contains("core.evil.test") && n.contains("not sent")), "{notes:?}");
    }

    #[tokio::test]
    async fn the_persons_address_wins_and_arena_is_not_asked() {
        let d = tempfile::tempdir().expect("temp");
        let server = arena(says(json!({"coreIntelUrl": null})), 0).await;
        let a = app(d.path(), &server.uri(), Some("https://mine.example.test/mcp"));
        learn(&a).await;
        assert_eq!(session(&a).0.as_deref(), Some("https://mine.example.test/mcp"));
    }

    #[tokio::test]
    async fn an_arena_that_fails_or_is_silent_leaves_the_guess_and_does_not_hold_the_start() {
        for answer in [ResponseTemplate::new(500), says(json!({})).set_delay(Duration::from_secs(60))] {
            let d = tempfile::tempdir().expect("temp");
            let server = arena(answer, 1).await;
            let a = app(d.path(), &server.uri(), None);
            let began = Instant::now();
            learn(&a).await;
            assert!(began.elapsed() < WAIT * 4, "{:?}", began.elapsed());
            assert_eq!(kept(&a), None);
            assert_eq!(address(&a).from, CoreIntelFrom::Guess);
        }
        // An old Arena's answer names it not: the guess, not "off".
        let d = tempfile::tempdir().expect("temp");
        let server = arena(says(json!({"version": "8.0.0"})), 1).await;
        let a = app(d.path(), &server.uri(), None);
        learn(&a).await;
        assert_eq!((kept(&a), address(&a).from), (Some(Published::Unknown), CoreIntelFrom::Guess));
    }
}
