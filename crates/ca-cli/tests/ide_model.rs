//! Another model, against the program as people run it: whatever a model says of itself (its window, the room for its
//! answer, whether it sees pictures and calls tools, its levels of thinking) is that of the model in force on every
//! face at once, whoever changed it and when: chosen between turns or while one runs, asked for one answer only, or
//! the same model that its server serves another way since.

#![cfg(unix)]

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    ide_with(home, folder, gateway, "large").await
}

/// The same, with this model.
async fn ide_with(home: &Path, folder: &Path, gateway: &str, model: &str) -> (Kill, Page) {
    ide_opened(home, folder, gateway, model, &[]).await
}

/// The same, opened with these words more (`--continue`).
async fn ide_opened(home: &Path, folder: &Path, gateway: &str, model: &str, more: &[&str]) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_MODEL"] {
        c.env_remove(v);
    }
    // None named: the first one listed is the chat's.
    if !model.is_empty() {
        c.env("ARENA_MODEL", model);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .args(more)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

/// The next message that is the one waited for; those passed over (and it) are kept in `seen`, in order.
async fn until_seen(page: &mut Page, seen: &mut Vec<Value>, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = match tokio::time::timeout(Duration::from_secs(30), page.next()).await {
            Ok(m) => m.expect("open").expect("ok"),
            Err(_) => panic!("not said in time; what was said: {seen:#?}"),
        };
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            seen.push(v.clone());
            if is(&v) {
                return v;
            }
        }
    }
}

async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    until_seen(page, &mut Vec::new(), is).await
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// A gateway's models as it says them now, the requests they were asked, and a gate a held answer waits for.
#[derive(Clone)]
struct Arena {
    models: Arc<Mutex<Vec<Value>>>,
    asked: Arc<Mutex<Vec<Value>>>,
    gate: Arc<(Mutex<bool>, Condvar)>,
    /// How the lists are answered: with this status, after so long.
    lists: Arc<Mutex<(u16, Duration)>>,
    /// How often the models were listed.
    listed: Arc<std::sync::atomic::AtomicUsize>,
}

fn model(id: &str, window: u64, most: u64, sees: bool, calls: bool, thinks: bool) -> Value {
    json!({"model_name": id, "model_info": {"max_input_tokens": window, "max_output_tokens": most,
        "supports_vision": sees, "supports_function_calling": calls, "supports_reasoning": thinks}})
}

/// Whether a request shows the model a picture.
fn shown(r: &Value) -> bool {
    r["messages"].to_string().contains("image_url")
}

impl Arena {
    fn new() -> Arena {
        Arena {
            models: Arc::new(Mutex::new(vec![
                model("large", 1_000_000, 64_000, true, true, true),
                model("small", 256_000, 8_000, false, true, false),
                model("tiny", 32_768, 4_096, false, false, false),
            ])),
            asked: Arc::default(),
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            lists: Arc::new(Mutex::new((200, Duration::ZERO))),
            listed: Arc::default(),
        }
    }

    fn holds(&self, on: bool) {
        *self.gate.0.lock().expect("lock") = !on;
        self.gate.1.notify_all();
    }

    fn requests(&self) -> Vec<Value> {
        self.asked.lock().expect("lock").clone()
    }

    async fn serve(&self) -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        for path in ["/v1/models", "/v1/model/info", "/v1/chat/completions"] {
            let me = self.clone();
            wiremock::Mock::given(wiremock::matchers::path(path))
                .respond_with(move |r: &wiremock::Request| me.answer(path, r))
                .mount(&server)
                .await;
        }
        server
    }

    fn answer(&self, path: &str, r: &wiremock::Request) -> wiremock::ResponseTemplate {
        let models = self.models.lock().expect("lock").clone();
        let (status, wait) = *self.lists.lock().expect("lock");
        let list = |v: Value| wiremock::ResponseTemplate::new(status).set_delay(wait).set_body_json(v);
        match path {
            "/v1/models" => {
                let ids: Vec<Value> = models.iter().map(|m| json!({"id": m["model_name"]})).collect();
                list(json!({"data": ids}))
            }
            "/v1/model/info" => {
                self.listed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                list(json!({"data": models}))
            }
            _ => {
                let body: Value = serde_json::from_slice(&r.body).expect("json");
                let sees = |m: &Value| m["model_name"] != body["model"] || m["model_info"]["supports_vision"] == true;
                let refused = shown(&body) && !models.iter().all(sees);
                self.asked.lock().expect("lock").push(body);
                if refused {
                    let why = json!({"error": {"message": "image input is not supported"}});
                    return wiremock::ResponseTemplate::new(400).set_body_json(why);
                }
                let open = self.gate.0.lock().expect("lock");
                let held = self.gate.1.wait_timeout_while(open, Duration::from_secs(20), |open| !*open);
                drop(held.expect("lock"));
                let said = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 9000, "completion_tokens": 3}});
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(format!("data: {said}\n\ndata: [DONE]\n\n"))
            }
        }
    }
}

fn setup(settings: Value) -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let mut all = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                         "tools.sandbox": "off"});
    for (k, v) in settings.as_object().expect("settings") {
        all[k] = v.clone();
    }
    std::fs::write(config.join("settings.json"), all.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    (home, tempfile::tempdir().expect("folder"))
}

/// The page's session once the gateway's list is in it.
async fn listed(page: &mut Page) -> Value {
    let first = until(page, |v| v["type"] == "state").await;
    if first["context"]["size"] == 1_000_000 {
        return first;
    }
    until(page, |v| v["type"] == "status" && v["context"]["size"] == 1_000_000).await
}

async fn choose(page: &mut Page, name: &str) -> Value {
    say(page, json!({"type": "model", "model": name})).await;
    until(page, |v| v["type"] == "status" && v["model"] == name).await
}

/// What the status bar, the ring and its popover, and the compaction's settings read.
fn window(v: &Value) -> Value {
    json!([v["model"], v["context"]["model"], v["context"]["size"], v["compact"]["reserve"], v["compact"]["tokens"]])
}

fn tools_of(request: &Value) -> Vec<String> {
    let names = request["tools"].as_array().into_iter().flatten();
    names.filter_map(|t| t["function"]["name"].as_str().map(str::to_string)).collect()
}

/// The start of a request: all before what was said in the session.
fn start_of(request: &Value) -> (String, String) {
    (request["messages"][0].to_string(), request["tools"].to_string())
}

#[tokio::test]
async fn a_model_chosen_brings_its_own_window_levels_and_tools_and_the_one_before_comes_back_whole() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    let first = listed(page).await;
    assert_eq!(window(&first), json!(["large", "large", 1_000_000, 64_000, 800_000]), "{first}");
    say(page, json!({"type": "thinking", "level": "high"})).await;
    until(page, |v| v["type"] == "status" && v["thinking"] == "high").await;
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_end").await;

    // From 1M to 256K: the window, the room for its answer, where it compacts, and a level it has not.
    let now = choose(page, "small").await;
    assert_eq!(window(&now), json!(["small", "small", 256_000, 8_000, 204_800]), "{now}");
    assert_eq!(now["thinking"], "default", "{now}");
    say(page, json!({"type": "context"})).await;
    let detail = until(page, |v| v["type"] == "context_detail").await;
    assert_eq!((&detail["context"]["size"], &detail["reserve"]), (&json!(256_000), &json!(8_000)), "{detail}");

    // To one with a small window that calls no tools: the tools held back are said so.
    let now = choose(page, "tiny").await;
    assert_eq!(window(&now)[2], 32_768, "{now}");
    say(page, json!({"type": "tool_settings"})).await;
    until(page, |v| v["type"] == "tool_settings").await;

    // And back: the window, and a request that begins as the first did, to the byte.
    let now = choose(page, "large").await;
    assert_eq!(window(&now), json!(["large", "large", 1_000_000, 64_000, 800_000]), "{now}");
    say(page, json!({"type": "thinking", "level": "high"})).await;
    say(page, json!({"type": "send", "text": "two"})).await;
    let mut seen = vec![];
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    let step = seen.iter().find(|v| v["type"] == "step_end").expect("a step");
    assert_eq!((&step["context"]["size"], &step["context"]["model"]), (&json!(1_000_000), &json!("large")), "{step}");
    let asked = arena.requests();
    assert_eq!(asked.len(), 2);
    assert_eq!(start_of(&asked[0]), start_of(&asked[1]), "the prompt cache holds");
}

#[tokio::test]
async fn a_small_window_holds_the_tools_back_from_the_very_next_message_and_a_large_one_sends_them_again() {
    let arena = Arena::new();
    arena.models.lock().expect("lock").push(model("slim", 32_768, 4_096, false, true, false));
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    let used = |v: &Value| v["context"]["used"].as_u64().expect("used");
    let large = used(&choose(page, "large").await);
    let slim = used(&choose(page, "slim").await);
    assert!(slim < large, "the tools held back are not counted: {slim} of {large}");
    for (name, words) in [("slim", "one"), ("large", "two")] {
        choose(page, name).await;
        say(page, json!({"type": "send", "text": words})).await;
        until(page, |v| v["type"] == "turn_end").await;
    }
    let asked = arena.requests();
    let (few, all) = (tools_of(&asked[0]), tools_of(&asked[1]));
    assert!(few.len() < all.len() && few.iter().all(|t| all.contains(t)), "{few:?} of {all:?}");
}

#[tokio::test]
async fn a_session_begun_in_a_small_window_is_given_what_a_large_one_has_with_the_model_that_has_it() {
    let arena = Arena::new();
    arena.models.lock().expect("lock").push(model("little", 16_384, 2_048, false, true, false));
    let server = arena.serve().await;
    let (home, folder) = setup(json!({"tools.debugger": true}));
    // Once, so that the models are known as the next one starts.
    {
        let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
        listed(&mut page).await;
    }
    let (_child, mut page) = ide_with(home.path(), folder.path(), &server.uri(), "little").await;
    let page = &mut page;
    let now = until(page, |v| v["type"] == "state").await;
    assert_eq!(now["context"]["size"], 16_384, "{now}");
    for (name, words) in [("little", "one"), ("large", "two"), ("small", "three"), ("large", "four")] {
        choose(page, name).await;
        say(page, json!({"type": "send", "text": words})).await;
        until(page, |v| v["type"] == "turn_end").await;
    }
    let asked = arena.requests();
    let debugs = |r: &Value| r.to_string().contains("debug_test");
    assert_eq!(asked.iter().map(debugs).collect::<Vec<_>>(), [false, true, true, true]);
    assert_eq!(start_of(&asked[1]), start_of(&asked[3]), "the large one's request begins as it did");
}

#[tokio::test]
async fn while_a_turn_runs_the_model_chosen_is_shown_and_the_window_is_still_the_one_that_answers() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    arena.holds(true);
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_start").await;
    say(page, json!({"type": "model", "model": "small"})).await;
    until(page, |v| v["type"] == "deferred" && v["of"] == "model").await;
    // A change that is said meanwhile: the model as chosen, whose answer it is, and no window of either.
    say(page, json!({"type": "mode", "mode": "auto-edit"})).await;
    let now = until(page, |v| v["type"] == "status").await;
    assert_eq!(now["model"], "small", "{now}");
    assert!(now.get("context").is_none(), "{now}");
    // Where the chat compacts is the answering one's still, in tokens too.
    assert_eq!((&now["compact"]["tokens"], &now["compact"]["reserve"]), (&json!(800_000), &json!(64_000)), "{now}");
    arena.holds(false);
    let mut seen = vec![];
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    let step = seen.iter().find(|v| v["type"] == "step_end").expect("a step");
    assert_eq!((&step["context"]["size"], &step["context"]["model"]), (&json!(1_000_000), &json!("large")), "{step}");
    // After it, the model and its window in one word.
    let now = until(page, |v| v["type"] == "status" && v["model"] == "small").await;
    assert_eq!(window(&now), json!(["small", "small", 256_000, 8_000, 204_800]), "{now}");
}

#[tokio::test]
async fn an_answer_asked_of_another_model_is_in_that_ones_window_and_the_sessions_own_comes_back() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    say(page, json!({"type": "thinking", "level": "high"})).await;
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    say(page, json!({"type": "again", "q": 1, "model": "small"})).await;
    let mut seen = vec![];
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    let began = seen.iter().position(|v| v["type"] == "turn_start").expect("begins");
    let said = seen[..began].iter().rfind(|v| v["type"] == "status").expect("whose answer it is");
    assert_eq!(window(said), json!(["small", "small", 256_000, 8_000, 204_800]), "{said}");
    let step = seen.iter().find(|v| v["type"] == "step_end").expect("a step");
    assert_eq!((&step["context"]["size"], &step["context"]["model"]), (&json!(256_000), &json!("small")), "{step}");
    let now = until(page, |v| v["type"] == "status" && v["model"] == "large").await;
    assert_eq!(window(&now), json!(["large", "large", 1_000_000, 64_000, 800_000]), "{now}");
    assert_eq!(now["thinking"], "high", "as it was: {now}");
}

#[tokio::test]
async fn a_list_that_says_something_else_of_the_model_in_force_is_taken_without_a_restart() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    // Its server serves it with another window, and blind.
    arena.models.lock().expect("lock")[0] = model("large", 131_072, 8_192, false, true, true);
    let (mut seen, mut tries) = (vec![], 0);
    let now = loop {
        say(page, json!({"type": "models"})).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        say(page, json!({"type": "context"})).await;
        let d = until_seen(page, &mut seen, |v| v["type"] == "context_detail").await;
        if d["context"]["size"] == 131_072 {
            break d;
        }
        tries += 1;
        assert!(tries < 40, "not taken");
    };
    assert_eq!(now["reserve"], 8_192, "{now}");
    let told = seen.iter().find(|v| v["type"] == "settings_changed").expect("the pickers are told");
    assert_eq!((&told["model_info"][0]["context"], &told["model_info"][0]["vision"]), (&json!(131_072), &json!(false)));
    let status = |v: &&Value| v["type"] == "status" && v["context"]["size"] == 131_072;
    let status = seen.iter().find(status).expect("and the window");
    assert_eq!(window(status), json!(["large", "large", 131_072, 8_192, 104_857]), "{status}");
    say(page, json!({"type": "send", "text": "two"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let asked = arena.requests();
    assert_eq!(start_of(&asked[0]), start_of(&asked[1]), "the same model: the request begins as it did");
}

#[tokio::test]
async fn a_list_asked_again_holds_no_message_back_and_one_not_answered_changes_nothing() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    // Past what a list just asked stands for.
    tokio::time::sleep(Duration::from_millis(3_200)).await;
    *arena.lists.lock().expect("lock") = (500, Duration::from_secs(3));
    say(page, json!({"type": "models"})).await;
    say(page, json!({"type": "send", "text": "one"})).await;
    let mut seen = vec![];
    let from = std::time::Instant::now();
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    assert!(from.elapsed() < Duration::from_secs(3), "the message waited for the list");
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    say(page, json!({"type": "context"})).await;
    let now = until_seen(page, &mut seen, |v| v["type"] == "context_detail").await;
    assert_eq!((&now["context"]["model"], &now["context"]["size"]), (&json!("large"), &json!(1_000_000)), "{now}");
    let told: Vec<_> = seen.iter().filter(|v| v["type"] == "notice" || v["type"] == "settings_changed").collect();
    assert!(told.is_empty(), "{told:?}");
}

#[tokio::test]
async fn a_picture_shown_before_is_named_to_a_model_that_sees_none_and_shown_again_to_one_that_does() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    std::fs::write(folder.path().join("shot.png"), b"\x89PNG\r\n\x1a\nbytes").expect("write");
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    for (name, words) in [("large", "See @shot.png"), ("small", "two"), ("small", "and"), ("large", "three")] {
        choose(page, name).await;
        say(page, json!({"type": "send", "text": words})).await;
        until(page, |v| v["type"] == "turn_end").await;
    }
    let asked = arena.requests();
    // The list's no is a hint: its server is asked once, and its own no holds until the model is chosen again.
    assert_eq!(asked.iter().map(shown).collect::<Vec<_>>(), [true, true, false, true, false, true]);
    for named in [&asked[2], &asked[4]] {
        assert!(named.to_string().contains(ca_agent::pictures::UNSEEN), "{named}");
    }
    assert_eq!(asked[0]["messages"][1], asked[5]["messages"][1], "as it was first shown");
    // The list asked again by itself says what it said: the server's no holds, and it is not asked once more.
    choose(page, "small").await;
    for (words, shows) in [("four", vec![true, false]), ("five", vec![false])] {
        let before = arena.requests().len();
        say(page, json!({"type": "send", "text": words})).await;
        until(page, |v| v["type"] == "turn_end").await;
        assert_eq!(arena.requests()[before..].iter().map(shown).collect::<Vec<_>>(), shows, "{words}");
        tokio::time::sleep(Duration::from_millis(3_200)).await;
        let lists = arena.listed.load(std::sync::atomic::Ordering::Relaxed);
        say(page, json!({"type": "models"})).await;
        while arena.listed.load(std::sync::atomic::Ordering::Relaxed) == lists {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// The person's providers written by hand while a chat is open: what they say of its model holds in it.
#[tokio::test]
async fn a_window_written_for_a_providers_model_is_the_open_chats_without_a_restart() {
    let arena = Arena::new();
    arena.models.lock().expect("lock").clear();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let file = home.path().join("config/credentials.json");
    let write = |context: u64| {
        let gpu = json!({"url": server.uri(), "models": ["mine"], "context": context});
        std::fs::write(&file, json!({"providers": {"gpu": gpu}}).to_string()).expect("providers");
    };
    write(65_536);
    let (_child, mut page) = ide_with(home.path(), folder.path(), &server.uri(), "gpu:mine").await;
    let page = &mut page;
    let has =
        |v: &Value, size: u64| matches!(v["type"].as_str(), Some("state" | "status")) && v["context"]["size"] == size;
    until(page, |v| has(v, 65_536)).await;
    write(131_072);
    let now = until(page, |v| has(v, 131_072)).await;
    assert_eq!(now["context"]["model"], "gpu:mine", "{now}");
}

#[tokio::test]
async fn the_window_the_person_sets_holds_for_a_model_nothing_is_said_of_and_from_the_moment_it_is_set() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    let now = choose(page, "nobody-knows").await;
    assert_eq!((&now["context"]["size"], &now["context"]["from"]), (&json!(32_768), &json!("unsaid")), "{now}");
    say(page, json!({"type": "set_setting", "key": "agent.context", "value": 65_536})).await;
    let now = until(page, |v| v["type"] == "status" && v["context"]["size"] == 65_536).await;
    assert_eq!(now["context"]["from"], "settings", "{now}");
    // What the gateway says of a model comes before it, as it did.
    let now = choose(page, "small").await;
    assert_eq!((&now["context"]["size"], &now["context"]["from"]), (&json!(256_000), &json!("gateway")), "{now}");
    // The settings' file changed by hand counts too, and a point chosen since stays with another model.
    say(page, json!({"type": "compact_at", "at": 50, "target": 20})).await;
    until(page, |v| v["type"] == "compact_set").await;
    let now = choose(page, "nobody-knows").await;
    assert_eq!((&now["compact"]["at"], &now["compact"]["target"]), (&json!(50), &json!(20)), "{now}");
    assert_eq!(now["compact"]["tokens"], 32_768, "{now}");
}

#[tokio::test]
async fn a_talk_too_long_for_the_model_chosen_is_shown_over_and_made_shorter_before_it_is_asked() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    for n in 0..5 {
        say(page, json!({"type": "send", "text": format!("{n} {}", "word ".repeat(16_000))})).await;
        until(page, |v| v["type"] == "turn_end").await;
    }
    let was = arena.requests().len();
    let now = choose(page, "tiny").await;
    let (used, size) = (now["context"]["used"].as_u64(), now["context"]["size"].as_u64());
    assert!(used > size, "{now}");
    say(page, json!({"type": "send", "text": "and now?"})).await;
    let mut seen = vec![];
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    let asked = arena.requests();
    assert!(asked.len() > was + 1, "a summary was asked first");
    let last = asked.last().expect("asked").to_string().len();
    assert!(last < 32_768 * 8, "{last}");
    // The summary too is asked with what that window holds, at the most characters a token is taken for.
    let long: Vec<usize> = asked[was..].iter().map(|r| r.to_string().len()).filter(|n| *n >= 32_768 * 8).collect();
    assert!(long.is_empty(), "sent longer than the window: {long:?}");
}

/// A message that waits for the turn to end, and a model chosen meanwhile: the turn ends as the model it began with,
/// and the message that waited is answered by the one chosen, in that one's window.
#[tokio::test]
async fn a_message_that_waited_for_the_turn_is_answered_by_the_model_chosen_meanwhile_in_its_window() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    arena.holds(true);
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_start").await;
    say(page, json!({"type": "send", "text": "two"})).await;
    until(page, |v| v["type"] == "queued").await;
    say(page, json!({"type": "model", "model": "small"})).await;
    until(page, |v| v["type"] == "deferred" && v["of"] == "model").await;
    arena.holds(false);
    let mut seen = vec![];
    for _ in 0..2 {
        until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    }
    let steps: Vec<Value> = seen.iter().filter(|v| v["type"] == "step_end").map(|v| v["context"].clone()).collect();
    let whose: Vec<_> = steps.iter().map(|c| (c["model"].clone(), c["size"].clone())).collect();
    assert_eq!(whose, [(json!("large"), json!(1_000_000)), (json!("small"), json!(256_000))], "{steps:?}");
    let asked = arena.requests();
    let models: Vec<&Value> = asked.iter().map(|r| &r["model"]).collect();
    assert_eq!(models, ["large", "small"], "who was asked");
    // Between the two the faces were told the window of the model that answers next.
    let ended = seen.iter().position(|v| v["type"] == "turn_end").expect("the first ends");
    let began = seen.iter().rposition(|v| v["type"] == "turn_start").expect("the second begins");
    let told = seen[ended..began].iter().rfind(|v| v["type"] == "status" && v["model"] == "small");
    let told = told.unwrap_or_else(|| panic!("no word of the new model before its answer: {:#?}", &seen[ended..began]));
    assert_eq!(window(told), json!(["small", "small", 256_000, 8_000, 204_800]), "{told}");
}

/// What its server says of the model that answers, changed while it answers: the turn goes on as it began, and the
/// session has it as soon as the turn has ended.
#[tokio::test]
async fn a_list_that_changes_while_an_answer_is_written_is_taken_when_the_answer_has_ended() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
    let page = &mut page;
    listed(page).await;
    // Past what a list just asked stands for.
    tokio::time::sleep(Duration::from_millis(3_200)).await;
    arena.holds(true);
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_start").await;
    arena.models.lock().expect("lock")[0] = model("large", 131_072, 8_192, false, true, true);
    say(page, json!({"type": "models"})).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    arena.holds(false);
    let mut seen = vec![];
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    let early: Vec<_> = seen.iter().filter(|v| v["context"]["size"] == 131_072).collect();
    assert!(early.is_empty(), "taken in the middle of the answer: {early:?}");
    let step = seen.iter().find(|v| v["type"] == "step_end").expect("a step");
    assert_eq!(step["context"]["size"], 1_000_000, "{step}");
    let now = until(page, |v| v["type"] == "status" && v["context"]["size"] == 131_072).await;
    assert_eq!(window(&now), json!(["large", "large", 131_072, 8_192, 104_857]), "{now}");
}

/// A chat left with another model than it began with, and opened again: it is that model's, with that one's window.
#[tokio::test]
async fn a_chat_opened_again_is_the_model_it_was_left_with_and_in_that_ones_window() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({}));
    {
        let (_child, mut page) = ide(home.path(), folder.path(), &server.uri()).await;
        let page = &mut page;
        listed(page).await;
        say(page, json!({"type": "send", "text": "one"})).await;
        until(page, |v| v["type"] == "turn_end").await;
        choose(page, "small").await;
    }
    let (_child, mut page) = ide_opened(home.path(), folder.path(), &server.uri(), "large", &["--continue"]).await;
    let page = &mut page;
    let is = |v: &Value| matches!(v["type"].as_str(), Some("state" | "status")) && v["context"]["size"] == 256_000;
    let now = until(page, is).await;
    assert_eq!(window(&now), json!(["small", "small", 256_000, 8_000, 204_800]), "{now}");
    say(page, json!({"type": "send", "text": "two"})).await;
    let mut seen = vec![];
    until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    let step = seen.iter().find(|v| v["type"] == "step_end").expect("a step");
    assert_eq!((&step["context"]["size"], &step["context"]["model"]), (&json!(256_000), &json!("small")), "{step}");
    assert_eq!(arena.requests().last().expect("asked")["model"], "small");
}

/// A chat whose model nobody chose (it is the first one listed), and that model no longer served: the first one that
/// is takes its place, with its own window and its own levels of thinking, and the next message is asked of it. A
/// model the person named stays theirs.
#[tokio::test]
async fn a_model_nobody_chose_that_is_no_longer_listed_gives_way_with_the_next_ones_window_and_thinking() {
    let arena = Arena::new();
    let server = arena.serve().await;
    let (home, folder) = setup(json!({"agent.thinking": "high"}));
    // Once, so that the models are known as the next one starts.
    {
        let (_child, mut page) = ide_with(home.path(), folder.path(), &server.uri(), "").await;
        listed(&mut page).await;
    }
    arena.models.lock().expect("lock").remove(0);
    let (_child, mut page) = ide_with(home.path(), folder.path(), &server.uri(), "").await;
    let page = &mut page;
    let mut seen = vec![];
    let is = |v: &Value| matches!(v["type"].as_str(), Some("state" | "status")) && v["model"] == "small";
    let now = until_seen(page, &mut seen, is).await;
    assert_eq!(seen[0]["model"], "large", "as it was kept: {}", seen[0]);
    assert_eq!(window(&now), json!(["small", "small", 256_000, 8_000, 204_800]), "{now}");
    assert_eq!(now["thinking"], "default", "a level it has not: {now}");
    say(page, json!({"type": "send", "text": "one"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let asked = arena.requests();
    let last = asked.last().expect("asked");
    assert_eq!(last["model"], "small");
    assert!(last.get("reasoning_effort").is_none() && last.get("thinking").is_none(), "{last}");
}
