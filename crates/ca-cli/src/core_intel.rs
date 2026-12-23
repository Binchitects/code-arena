//! Where Core Intel's tools are. Arena says it (`GET /api/info`, `coreIntelUrl`); what it last said is kept in the data
//! folder, so that a start does not wait for it. The rules of which address is used are [`Connection::core_intel`].

use std::time::Duration;

use ca_arena::types::Info;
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
    let text = std::fs::read_to_string(app.paths.data.join(FILE)).ok()?;
    let k: Kept = serde_json::from_str(&text).ok()?;
    (Some(&k.arena) == app.connection.url.as_ref()).then_some(k.said)
}

/// Keeps what Arena said for the next start. A folder that cannot be written only means it is asked again.
pub fn keep(app: &App, said: &Published) {
    let Some(arena) = app.connection.url.clone() else { return };
    write(&app.paths.data.join(FILE), arena, said.clone());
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
