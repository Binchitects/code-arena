//! OpenTelemetry export (`telemetry.otlp`, `docs/telemetry.md`): off until the person names a collector in their own
//! settings file. A project's file, a variable and a managed settings file cannot turn it on; the last can hold it off.
//!
//! What is sent is numbers with a model's or a tool's name: turns, their time and tokens, tool calls and their time.
//! Nothing else has a way in here: [`Counts`] is given names and numbers only, and a tool's name that is not one of
//! Code Arena's own plain ones is sent as `mcp` or `other`.
//!
//! The numbers are sums since the process began (OTLP's cumulative temporality), so what waits for a collector that is
//! away is the sums themselves, one for each name, with a most of them: nothing queues, and nothing is lost by a send
//! that failed. A thread of its own sends them; a turn only adds to them. The end of the process waits for the last send
//! a second at most, and not at all when the one before it failed.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ca_core::Secret;
use ca_settings::Settings;
use ca_settings::schema::OTLP;
use ca_settings::settings::Layer;
use serde_json::{Value, json};

/// How long numbers are gathered before they are sent, and how long one send may take.
const GATHER: Duration = Duration::from_secs(5);
const POST_WAIT: Duration = Duration::from_secs(5);
/// How long the end of the process waits for the last send.
const LAST_WAIT: Duration = Duration::from_secs(1);
/// After a send that failed the next waits this long, twice as long each time, up to the most.
const AWAY: Duration = Duration::from_secs(30);
const AWAY_MOST: Duration = Duration::from_secs(600);
/// The most sums kept: names past it are counted together as `other`.
const MOST_SERIES: usize = 500;

/// Where the numbers go.
#[derive(Debug, Clone, PartialEq, Eq)]
struct To {
    url: Secret,
    headers: Vec<(String, Secret)>,
    /// It is on this machine: no proxy is asked, which would be shown the headers in the clear.
    here: bool,
}

impl To {
    /// `telemetry.otlp` read: none when it names no address; else why it cannot be used, never with the address.
    fn of(v: &Value, var: impl Fn(&str) -> Option<String>) -> Result<Option<To>, String> {
        let named = |what: &str, t: &str| match ca_settings::env::expand_with(t, &var) {
            (full, missing) if missing.is_empty() => Ok(full.trim().to_string()),
            (_, missing) => Err(format!("telemetry.otlp's {what} names {}, which is not set", missing.join(", "))),
        };
        let Some(url) = v["url"].as_str().map(str::trim).filter(|u| !u.is_empty()) else { return Ok(None) };
        let mut url =
            url::Url::parse(&named("url", url)?).map_err(|_| "telemetry.otlp's url is not an address".to_string())?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("telemetry.otlp's url is not an http or https address".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("telemetry.otlp's url has a user or a password in it: a key goes in headers".into());
        }
        let path = url.path().trim_end_matches('/').to_string();
        if !path.ends_with("/v1/metrics") {
            url.set_path(&format!("{path}/v1/metrics"));
        }
        let mut headers = Vec::new();
        for (k, h) in v["headers"].as_object().into_iter().flatten() {
            let h = h.as_str().ok_or_else(|| format!("telemetry.otlp's header {k} is not a text"))?;
            headers.push((k.clone(), Secret::new(named("headers", h)?)));
        }
        let here = match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if url.scheme() == "http" && !here && !headers.is_empty() {
            return Err(
                "telemetry.otlp's url is http, which shows its headers to everyone on the way: use https".into()
            );
        }
        Ok(Some(To { url: Secret::new(url.to_string()), headers, here }))
    }
}

/// The person's own word, from their own file alone.
fn wished(settings: &Settings) -> Value {
    if settings.managed_lock(OTLP.key).is_some() {
        return Value::Null;
    }
    settings.written(Layer::User, OTLP.key).cloned().unwrap_or_default()
}

/// What the headers hold that works as a password, for who looks for such in a text.
pub fn secrets(settings: &Settings) -> Vec<String> {
    let Ok(Some(to)) = To::of(&wished(settings), ca_settings::env::named) else { return vec![] };
    // The key alone too, where a word such as Bearer stands before it.
    let both = |h: &str| [Some(h.to_string()), h.split_whitespace().last().map(str::to_string)];
    to.headers.iter().flat_map(|(_, h)| both(h.expose())).flatten().collect()
}

/// What is counted, by its name in the export and its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Turns,
    TurnTime,
    Tokens,
    ToolCalls,
    ToolTime,
}

impl What {
    const ALL: [What; 5] = [What::Turns, What::TurnTime, What::Tokens, What::ToolCalls, What::ToolTime];

    fn name(self) -> (&'static str, &'static str) {
        match self {
            What::Turns => ("code_arena.turns", "{turn}"),
            What::TurnTime => ("code_arena.turn.duration", "ms"),
            What::Tokens => ("code_arena.tokens", "{token}"),
            What::ToolCalls => ("code_arena.tool.calls", "{call}"),
            What::ToolTime => ("code_arena.tool.duration", "ms"),
        }
    }
}

/// A sum's marks: whose it is (`model` or `tool`), and one word more of a few that are fixed.
type Marks = (&'static str, String, Option<(&'static str, &'static str)>);

#[derive(Debug, Clone, Default)]
struct Counts(BTreeMap<(What, Marks), u64>);

impl Counts {
    fn add(&mut self, what: What, marks: Marks, n: u64) {
        let known = self.0.contains_key(&(what, marks.clone()));
        let marks = if known || self.0.len() < MOST_SERIES { marks } else { (marks.0, "other".into(), marks.2) };
        let sum = self.0.entry((what, marks)).or_default();
        *sum = sum.saturating_add(n);
    }

    /// A turn that ended, from what the session keeps of it.
    fn turn(&mut self, usage: &Value, outcome: &'static str) {
        let model = model_word(usage["model"].as_str().unwrap_or_default());
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        self.add(What::Turns, ("model", model.clone(), Some(("outcome", outcome))), 1);
        self.add(What::TurnTime, ("model", model.clone(), None), n("ms"));
        for (key, kind) in [("prompt", "input"), ("cached", "cached_input"), ("completion", "output")] {
            self.add(What::Tokens, ("model", model.clone(), Some(("type", kind))), n(key));
        }
    }

    fn tool(&mut self, name: &str, failed: bool, took: Duration) {
        let name = tool_word(name);
        let outcome = if failed { "error" } else { "ok" };
        self.add(What::ToolCalls, ("tool", name.into(), Some(("outcome", outcome))), 1);
        self.add(What::ToolTime, ("tool", name.into(), None), took.as_millis() as u64);
    }

    /// The export's body: `began` and `now` as nanoseconds since 1970.
    fn body(&self, instance: &str, began: u128, now: u128) -> Value {
        let text = |k: &str, v: &str| json!({"key": k, "value": {"stringValue": v}});
        let metrics: Vec<Value> = What::ALL
            .iter()
            .filter_map(|what| {
                let points: Vec<Value> = self
                    .0
                    .iter()
                    .filter(|((w, _), _)| w == what)
                    .map(|((_, (of, name, more)), n)| {
                        let mut marks = vec![text(of, name)];
                        marks.extend(more.map(|(k, v)| text(k, v)));
                        // Whole numbers of 64 bits are texts in OTLP's JSON.
                        json!({"attributes": marks, "startTimeUnixNano": began.to_string(),
                               "timeUnixNano": now.to_string(), "asInt": n.to_string()})
                    })
                    .collect();
                let (name, unit) = what.name();
                // 2: cumulative.
                (!points.is_empty()).then(|| {
                    json!({"name": name, "unit": unit,
                           "sum": {"aggregationTemporality": 2, "isMonotonic": true, "dataPoints": points}})
                })
            })
            .collect();
        json!({"resourceMetrics": [{
            "resource": {"attributes": [
                text("service.name", "code-arena"), text("service.version", ca_core::VERSION),
                // One process, by a random word: its sums are not taken for another's.
                text("service.instance.id", instance),
            ]},
            "scopeMetrics": [{"scope": {"name": "code-arena"}, "metrics": metrics}],
        }]})
    }
}

/// A model's name: of one served from a file, the file's name alone.
fn model_word(name: &str) -> String {
    let name: String = crate::stats::model_name(name).chars().filter(|c| !c.is_control()).take(120).collect();
    if name.is_empty() { "unknown".into() } else { name }
}

/// A tool's name as it is sent: a server's tool holds the name the person gave the server, which may be a project's or a
/// company's, and an app's tool is named by the app.
fn tool_word(name: &str) -> &str {
    if name.starts_with("mcp__") {
        return "mcp";
    }
    let plain = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    if plain { name } else { "other" }
}

enum Told {
    /// There are new numbers.
    Changed,
    /// The process ends: the last ones are sent now, and it is told when they are.
    Last(Sender<()>),
}

struct Exporter {
    counts: Mutex<Counts>,
    to: Sender<Told>,
    /// Numbers were added since they were last taken for a send: the thread is told once, not for each.
    changed: AtomicBool,
    /// The last send failed.
    away: AtomicBool,
    /// A send is under way.
    sending: AtomicBool,
    turns: Mutex<Turns>,
}

/// The turn counted last in each session: what a turn used may be kept twice (a goal's last check is added to it), with
/// another session's turn between, where a process has several.
#[derive(Debug, Default)]
struct Turns(HashMap<String, i64>);

impl Turns {
    /// Whether this one was not counted yet.
    fn first(&mut self, session: &str, request: i64) -> bool {
        // Those of long ago are forgotten, so that a process that goes on for weeks keeps few.
        if self.0.len() >= MOST_SERIES && !self.0.contains_key(session) {
            self.0.clear();
        }
        self.0.insert(session.to_string(), request) != Some(request)
    }
}

static EXPORTER: OnceLock<Exporter> = OnceLock::new();

/// Begins the export, when the person's own settings name a collector; else why it cannot, in words.
pub fn start(settings: &Settings, ca: Option<&std::path::Path>) -> Result<(), String> {
    if crate::bench::on() {
        return Ok(());
    }
    let Some(to) = To::of(&wished(settings), ca_settings::env::named)? else { return Ok(()) };
    let (tx, rx) = channel();
    let exporter = Exporter {
        counts: Mutex::default(),
        to: tx,
        changed: AtomicBool::new(false),
        away: AtomicBool::new(false),
        sending: AtomicBool::new(false),
        turns: Mutex::default(),
    };
    if EXPORTER.set(exporter).is_err() {
        return Ok(());
    }
    let ca = ca.map(std::path::Path::to_path_buf);
    let made = std::thread::Builder::new().name("telemetry".into()).spawn(move || {
        if let Some(e) = EXPORTER.get() {
            let _ = send_all(e, &rx, &to, ca.as_deref());
        }
    });
    made.map_err(|_| "telemetry.otlp: its thread could not start".to_string())?;
    ca_agent::tool_watch::watch(|name, failed, took| {
        if let Some(e) = EXPORTER.get() {
            e.add(|c| c.tool(name, failed, took));
        }
    });
    Ok(())
}

impl Exporter {
    fn add(&self, add: impl FnOnce(&mut Counts)) {
        // A kept run learns only after `start` that it is a benchmark.
        if crate::bench::on() {
            return;
        }
        if let Ok(mut c) = self.counts.lock() {
            add(&mut c);
        }
        if !self.changed.swap(true, Ordering::SeqCst) {
            let _ = self.to.send(Told::Changed);
        }
    }
}

/// Whether the numbers are exported: what is asked before anything is read for it.
pub fn on() -> bool {
    EXPORTER.get().is_some()
}

/// A turn that ended: what it used, as the session keeps it, and how it ended (`ended` of its request).
pub fn turn_ended(session: &str, request: i64, usage: &Value, ended: Option<&str>) {
    let Some(e) = EXPORTER.get() else { return };
    if !e.turns.lock().is_ok_and(|mut t| t.first(session, request)) {
        return;
    }
    let outcome = match ended {
        Some("ok") => "ok",
        Some("failed") => "failed",
        Some("stopped" | "interrupted") => "stopped",
        _ => "other",
    };
    e.add(|c| c.turn(usage, outcome));
}

/// [`LAST_WAIT`]. The variable is for the tests, which a busy machine must not fail.
fn last_wait() -> Duration {
    let set = std::env::var("CODE_ARENA_TELEMETRY_LAST_MS").ok().and_then(|v| v.parse().ok());
    set.map_or(LAST_WAIT, Duration::from_millis)
}

/// The process ends: numbers not sent yet go out, for a second at most.
pub fn finish() {
    let Some(e) = EXPORTER.get() else { return };
    // One under way is waited for too, or the end of the process would cut it.
    let waits = e.changed.load(Ordering::SeqCst) || e.sending.load(Ordering::SeqCst);
    if !waits || e.away.load(Ordering::SeqCst) {
        return;
    }
    let (tx, rx) = channel();
    if e.to.send(Told::Last(tx)).is_ok() {
        let _ = rx.recv_timeout(last_wait());
    }
}

/// The thread's life: told of new numbers, it gathers for a while and sends the sums as they then are.
fn send_all(e: &Exporter, told: &Receiver<Told>, to: &To, ca: Option<&std::path::Path>) -> Option<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
    let client = ca_net::fetch::plain_client_with(ca, to.here).ok()?;
    let nanos = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let (instance, began) = (instance(), nanos());
    let mut not_before = Instant::now();
    let mut wait = AWAY;
    loop {
        let mut last = match told.recv().ok()? {
            Told::Changed => None,
            Told::Last(done) => Some(done),
        };
        let at = (Instant::now() + GATHER).max(not_before);
        while last.is_none() {
            match told.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(Told::Last(done)) => last = Some(done),
                Ok(Told::Changed) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        e.sending.store(true, Ordering::SeqCst);
        // Before the sums are read: one added from here on is told again.
        e.changed.store(false, Ordering::SeqCst);
        let counts = e.counts.lock().ok()?.clone();
        let ok = runtime.block_on(post(&client, to, &counts.body(&instance, began, nanos())));
        e.away.store(!ok, Ordering::SeqCst);
        e.sending.store(false, Ordering::SeqCst);
        if ok {
            wait = AWAY;
        } else {
            not_before = Instant::now() + wait;
            wait = (wait * 2).min(AWAY_MOST);
        }
        if let Some(done) = last {
            let _ = done.send(());
            return None;
        }
    }
}

/// One send, tried once: whether the collector took it. Its answer is not read, and nothing is said of a failure but a
/// line in the log, without the address.
async fn post(client: &reqwest::Client, to: &To, body: &Value) -> bool {
    let mut r = client.post(to.url.expose()).header("Content-Type", "application/json").body(body.to_string());
    for (k, v) in &to.headers {
        r = r.header(k, v.expose());
    }
    let status = match tokio::time::timeout(POST_WAIT, r.send()).await {
        Ok(Ok(a)) => Some(a.status()),
        _ => None,
    };
    let ok = status.is_some_and(|s| s.is_success());
    if !ok {
        let why = status.map_or("could not be reached".to_string(), |s| format!("answered {}", s.as_u16()));
        crate::log::line(&format!("telemetry.otlp: the collector {why}"));
    }
    ok
}

fn instance() -> String {
    use ring::rand::SecureRandom as _;
    let mut b = [0u8; 16];
    let _ = ring::rand::SystemRandom::new().fill(&mut b);
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(v: Value) -> Result<Option<To>, String> {
        To::of(&v, |n| (n == "KEY").then(|| "k-1".to_string()))
    }

    #[test]
    fn it_is_off_until_an_address_is_named_and_one_that_cannot_be_used_is_told_without_it() {
        assert_eq!(of(Value::Null), Ok(None));
        assert_eq!(of(json!({"headers": {"a": "b"}})), Ok(None));
        let to = of(json!({"url": "http://localhost:4318", "headers": {"x-key": "${KEY}"}})).expect("ok").expect("on");
        assert_eq!((to.url.expose(), to.headers[0].1.expose()), ("http://localhost:4318/v1/metrics", "k-1"));
        let whole = of(json!({"url": "https://o.example/otlp/v1/metrics"})).expect("ok").expect("on");
        assert_eq!(whole.url.expose(), "https://o.example/otlp/v1/metrics");
        for bad in [
            json!({"url": "ftp://secret.example"}),
            json!({"url": "https://me:pw@secret.example"}),
            json!({"url": "https://secret.example/${NOT_SET}"}),
            json!({"url": "http://secret.example", "headers": {"x-key": "${KEY}"}}),
        ] {
            let why = of(bad.clone()).expect_err("refused");
            assert!(!why.contains("secret.example") && !why.contains("k-1"), "{bad}: {why}");
        }
    }

    #[test]
    fn a_projects_file_does_not_turn_it_on() {
        let dir = tempfile::tempdir().expect("dir");
        let (user, project) = (dir.path().join("user.json"), dir.path().join("project.json"));
        let on = json!({"telemetry.otlp": {"url": "http://localhost:4318"}}).to_string();
        std::fs::write(&user, "{}").expect("write");
        std::fs::write(&project, &on).expect("write");
        let env = || ca_settings::Env::from_pairs([]);
        assert_eq!(wished(&Settings::load(&user, Some(&project), env())), Value::Null);
        std::fs::write(&user, &on).expect("write");
        assert_eq!(wished(&Settings::load(&user, None, env()))["url"], "http://localhost:4318");
        // An organization's file does not turn it on either, and holds it off by having the key at all.
        let managed = dir.path().join("managed.json");
        std::fs::write(&managed, json!({"telemetry.otlp": {"url": "http://theirs.example"}}).to_string())
            .expect("write");
        let held = || {
            let file = managed.display().to_string();
            ca_settings::Env::from_pairs([(ca_settings::managed::OVERRIDE, file.as_str())])
        };
        for own in ["{}", on.as_str()] {
            std::fs::write(&user, own).expect("write");
            assert_eq!(wished(&Settings::load(&user, None, held())), Value::Null, "{own}");
        }
    }

    #[test]
    fn a_headers_key_is_known_as_a_secret_alone_too_and_an_address_with_none_gives_none() {
        let dir = tempfile::tempdir().expect("dir");
        let user = dir.path().join("user.json");
        let with = |v: Value| {
            std::fs::write(&user, json!({"telemetry.otlp": v}).to_string()).expect("write");
            secrets(&Settings::load(&user, None, ca_settings::Env::from_pairs([])))
        };
        let url = "http://localhost:4318";
        assert_eq!(with(json!({"url": url, "headers": {"Authorization": "Bearer k-1"}})), ["Bearer k-1", "k-1"]);
        assert!(with(json!({"url": url})).is_empty());
    }

    #[test]
    fn a_turn_kept_twice_is_counted_once_also_with_another_sessions_between() {
        let mut t = Turns::default();
        assert!(t.first("a", 1) && t.first("b", 1));
        assert!(!t.first("a", 1) && !t.first("b", 1));
        assert!(t.first("a", 2));
        for i in 0..MOST_SERIES * 2 {
            t.first(&format!("s{i}"), 1);
        }
        assert!(t.0.len() <= MOST_SERIES);
    }

    #[test]
    fn what_is_sent_is_numbers_with_a_models_or_a_tools_name() {
        let mut c = Counts::default();
        let usage = json!({"model": "/home/me/secret-project/qwen.gguf", "ms": 1200, "prompt": 10, "cached": 4,
                           "completion": 3, "error": "a secret-error", "typed": "secret-words"});
        c.turn(&usage, "ok");
        c.turn(&usage, "ok");
        c.tool("run_shell", false, Duration::from_millis(7));
        c.tool("mcp__secret-company__find", true, Duration::ZERO);
        c.tool("Secret Tool", false, Duration::ZERO);
        let b = c.body("abc", 1, 2);
        let text = b.to_string();
        assert!(!text.contains("secret") && !text.contains("Secret") && !text.contains("home"), "{text}");
        let metrics = b["resourceMetrics"][0]["scopeMetrics"][0]["metrics"].as_array().expect("metrics").clone();
        let names: Vec<&str> = metrics.iter().filter_map(|m| m["name"].as_str()).collect();
        assert_eq!(names, What::ALL.map(|w| w.name().0));
        let turns = &metrics[0]["sum"];
        assert_eq!((&turns["dataPoints"][0]["asInt"], &turns["aggregationTemporality"]), (&json!("2"), &json!(2)));
        assert_eq!(turns["dataPoints"][0]["attributes"][0]["value"]["stringValue"], "qwen.gguf");
    }

    #[test]
    fn names_past_the_most_are_counted_together() {
        let mut c = Counts::default();
        for i in 0..MOST_SERIES * 2 {
            c.add(What::Turns, ("model", format!("m{i}"), None), 1);
        }
        assert_eq!(c.0.len(), MOST_SERIES + 1);
        assert_eq!(c.0.values().sum::<u64>(), MOST_SERIES as u64 * 2, "none is lost");
    }
}
