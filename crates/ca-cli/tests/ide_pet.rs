//! The PET's side of the driver, against the program as people run it: a quick task started from a second face
//! (the PET is one more) is answered with the key it gave, so only that face takes the answer as its own, is listed
//! once in the jobs every face sees, and is opened from there; a window's place kept is in the `state` of every face
//! and of the next IDE; and `code-arena pet` with no IDE open says so and ends with 1.

#![cfg(unix)]

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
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

fn program(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// The IDE started on a folder, served to pages: its address.
fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, String) {
    let mut child = program(home)
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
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
    (child, url)
}

/// A page connected to the IDE at `url`.
async fn page(url: &str) -> Page {
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    tokio_tungstenite::connect_async(r).await.expect("the page connects").0
}

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// A character's folder made by the program itself, and brought in: its id.
fn brought_in(home: &Path, folder: &Path) {
    let new = program(home).args(["pet", "new"]).arg(folder).output().expect("runs");
    assert!(new.status.success(), "{new:?}");
    let import = program(home).args(["pet", "import", "--yes"]).arg(folder).output().expect("runs");
    assert!(import.status.success(), "{import:?}");
}

/// A folder and a home for the IDE: settings that keep it to itself.
fn setting_up() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "ask", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false, "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    (home, tempfile::tempdir().expect("folder"))
}

#[tokio::test]
async fn a_quick_task_from_a_second_face_is_its_own_listed_once_and_opened_and_a_place_kept_outlives_the_ide() {
    let gateway = wiremock::MockServer::start().await;
    // The task's model holds its answer, so the task is at work while it is listed.
    let held = wiremock::ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(
            "data: {\"choices\": [{\"delta\": {\"content\": \"Done.\"}, \"finish_reason\": \"stop\"}]}\n\ndata: [DONE]\n\n",
        )
        .set_delay(Duration::from_secs(300));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(held).mount(&gateway).await;
    let (home, folder) = setting_up();
    let (child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let (mut window, mut pet) = (page(&url).await, page(&url).await);
    until(&mut window, |v| v["type"] == "state").await;
    until(&mut pet, |v| v["type"] == "state").await;

    say(&mut pet, json!({"type": "agent_task_new", "prompt": "Look over the notes.", "edits": false, "key": "pet:1"}))
        .await;
    let started = until(&mut pet, |v| v["type"] == "agent_task_new").await;
    assert_eq!((started["key"].as_str(), &started["error"]), (Some("pet:1"), &Value::Null), "{started}");
    let id = started["id"].as_str().expect("id").to_string();
    // The other face hears the same answer, with the PET's key: not its own.
    let heard = until(&mut window, |v| v["type"] == "agent_task_new").await;
    assert_eq!(heard["key"], "pet:1");
    // One refused carries its key too.
    say(&mut pet, json!({"type": "agent_task_new", "prompt": " ", "edits": false, "key": "pet:2"})).await;
    let refused = until(&mut pet, |v| v["type"] == "agent_task_new").await;
    assert_eq!(refused["key"], "pet:2");
    assert!(refused["error"].is_string(), "{refused}");

    say(&mut window, json!({"type": "jobs"})).await;
    let all = until(&mut window, |v| v["type"] == "jobs").await["items"].as_array().cloned().unwrap_or_default();
    let ours: Vec<&Value> = all.iter().filter(|j| j["title"] == "Look over the notes.").collect();
    assert_eq!(ours.len(), 1, "listed once: {all:?}");
    assert_eq!((&ours[0]["kind"], &ours[0]["state"]), (&json!("sub-agent"), &json!("running")), "{all:?}");
    let job = ours[0]["id"].as_str().expect("job id").to_string();
    assert!(job.ends_with(&id), "{job} is task {id}");
    say(&mut pet, json!({"type": "job_open", "id": job})).await;
    let opened = until(&mut pet, |v| v["type"] == "job_open" && v["id"] == job.as_str()).await;
    assert_eq!(opened["agent_task"], id.as_str(), "{opened}");

    // A window's place: kept for the person, said to every face that comes, and by the next IDE.
    say(&mut pet, json!({"type": "place_keep", "key": "pet", "x": 1500, "y": 60})).await;
    say(&mut pet, json!({"type": "place_keep", "key": "../away", "x": 1, "y": 2})).await;
    // A face's messages are taken in the order sent: once the jobs are answered, the places were kept.
    say(&mut pet, json!({"type": "jobs"})).await;
    until(&mut pet, |v| v["type"] == "jobs").await;
    let mut late = page(&url).await;
    let seen = until(&mut late, |v| v["type"] == "state").await["places"].clone();
    assert_eq!(seen, json!({"pet": {"x": 1500.0, "y": 60.0}}));
    drop((window, pet, late, child));
    let other = tempfile::tempdir().expect("another folder");
    let (_child, url) = ide(home.path(), other.path(), &gateway.uri());
    let mut next = page(&url).await;
    let places = until(&mut next, |v| v["type"] == "state").await["places"].clone();
    assert_eq!(places, json!({"pet": {"x": 1500.0, "y": 60.0}}), "the person's, whatever the folder");
}

#[test]
fn the_pet_command_with_no_ide_open_says_so_and_ends_with_1() {
    let (home, _folder) = setting_up();
    let out = program(home.path()).arg("pet").output().expect("runs");
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("No Code Arena IDE is open."), "{said}");
}

#[test]
fn the_help_names_what_a_person_types_and_with_none_there_the_words_say_so() {
    let home = tempfile::tempdir().expect("home");
    let help = program(home.path()).args(["pet", "--help"]).output().expect("runs");
    let text = String::from_utf8_lossy(&help.stdout).into_owned();
    assert!(help.status.success(), "{text}");
    for word in ["  on ", "  off ", "  stop ", "  status ", "  login "] {
        assert!(text.contains(word), "{word} in {text}");
    }
    for word in ["  stay ", "  card "] {
        assert!(!text.contains(word), "{word} in {text}");
    }
    let run = |words: &[&str]| program(home.path()).args(words).output().expect("runs");
    let status = run(&["pet", "status", "--json"]);
    let said: Value = serde_json::from_slice(&status.stdout).expect("json");
    assert_eq!((&said["on"], &said["process"]), (&json!(false), &Value::Null), "{said}");
    assert!(run(&["pet", "stop"]).status.success(), "nothing to stop is no fault");
    // Off, none stays; and a home of one's own is not known to the desktop, so there is no start at login.
    for words in [&["pet", "stay"][..], &["pet", "stay", "--login"], &["pet", "login", "on"]] {
        let said = run(words);
        assert_eq!(said.status.code(), Some(1), "{words:?}");
        assert!(!said.stderr.is_empty() && said.stdout.is_empty(), "{words:?}: {said:?}");
    }
}

/// Turned off, nothing of the PET is started when the person logs in: `off` takes its entry with the desktop away, and
/// `on` puts it back for one who had it. The desktop's folders are the test's own.
#[cfg(target_os = "linux")]
#[test]
fn off_takes_the_start_at_login_away_and_on_brings_it_back_for_one_who_had_it() {
    let home = tempfile::tempdir().expect("home");
    let (config, data) = (home.path().join("config"), home.path().join("data"));
    std::fs::create_dir_all(config.join("code-arena")).expect("config");
    // It closes with the IDE here, so that `on` starts no process.
    let settings = json!({"pet.enabled": true, "pet.background": false});
    std::fs::write(config.join("code-arena/settings.json"), settings.to_string()).expect("settings");
    let run = |words: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env_remove("CODE_ARENA_HOME").env("HOME", home.path()).env("NO_COLOR", "1");
        c.env("XDG_CONFIG_HOME", &config).env("XDG_DATA_HOME", &data);
        for v in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"] {
            c.env_remove(v);
        }
        let out = c.args(words).output().expect("runs");
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let entry = config.join("autostart/code-arena-pet.desktop");
    // One who never asked for it has none, and `off` and `on` make none.
    assert_eq!(run(&["pet", "off"]).0, Some(0));
    assert_eq!(run(&["pet", "on"]).0, Some(0));
    assert!(!entry.exists());
    let (code, said) = run(&["pet", "login", "on"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(std::fs::read_to_string(&entry).expect("an entry").contains("pet stay --login"));
    let (code, said) = run(&["pet", "off"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("no longer comes when you log in"), "{said}");
    assert!(!entry.exists(), "off: nothing is started at a login");
    assert_eq!(run(&["pet", "login", "status"]).1.trim(), "off");
    // An update in between runs `install`, which brings back what an uninstall took away, and not this.
    let _ = run(&["install"]);
    assert!(!entry.exists(), "the PET is off still");
    let (code, said) = run(&["pet", "on"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("comes when you log in, as before"), "{said}");
    assert!(entry.exists());
    // Turned off in the settings file, where `off` was never said: the desktop starts it once more at the next login,
    // for nothing, and that takes the entry away. It is back when the PET stays again, however it was turned on.
    let keep = |on: bool| {
        let settings = json!({"pet.enabled": on, "pet.background": true});
        std::fs::write(config.join("code-arena/settings.json"), settings.to_string()).expect("settings");
    };
    keep(false);
    assert_eq!(run(&["pet", "stay", "--login"]).0, Some(1));
    assert!(!entry.exists(), "nothing is started at the next login");
    // A start by hand of one that is off takes nothing away and brings nothing back.
    assert_eq!(run(&["pet", "stay"]).0, Some(1));
    assert!(!entry.exists());
    keep(true);
    // No desktop here: it cannot show a card and ends, having put its start at login back first.
    assert_eq!(run(&["pet", "stay"]).0, Some(1));
    assert!(entry.exists(), "it stays again, and comes at login as before");
    let settings = json!({"pet.enabled": true, "pet.background": false});
    std::fs::write(config.join("code-arena/settings.json"), settings.to_string()).expect("settings");
    // The person's own word after an `off` is the last one: `on` brings nothing back against it.
    assert_eq!(run(&["pet", "off"]).0, Some(0));
    assert_eq!(run(&["pet", "login", "off"]).0, Some(0));
    assert_eq!(run(&["pet", "on"]).0, Some(0));
    assert!(!entry.exists());
}

#[tokio::test]
async fn a_page_is_given_the_characters_and_their_frames_and_told_how_the_work_stands_but_brings_nothing_in() {
    let gateway = wiremock::MockServer::start().await;
    let (home, folder) = setting_up();
    let own = folder.path().join("my-cat");
    brought_in(home.path(), &own);
    // A project's folder is never looked in, and one put beside the settings has to be looked at first.
    let beside = home.path().join("config").join("pets").join("new-one");
    std::fs::create_dir_all(beside.parent().expect("a parent")).expect("made");
    let made = program(home.path()).args(["pet", "new"]).arg(&beside).output().expect("runs");
    assert!(made.status.success(), "{made:?}");
    let (_child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let mut page = page(&url).await;

    say(&mut page, json!({"type": "pets"})).await;
    let all = until(&mut page, |v| v["type"] == "pets").await;
    let ids: Vec<_> = all["items"].as_array().expect("items").iter().map(|i| i["id"].clone()).collect();
    assert_eq!(ids, ["anar", "pebble", "fanoos", "new-one", "my-cat"], "{all}");
    assert_eq!(
        (&all["chosen"], &all["items"][3]["new"], &all["items"][4]["new"]),
        (&json!("anar"), &json!(true), &Value::Null)
    );

    let ask = |id: &str, key: &str, have: &Value| json!({"type": "pet_strip", "id": id, "state": "sleeping", "px": 96, "key": key, "have": have});
    say(&mut page, ask("anar", "1", &Value::Null)).await;
    let first = until(&mut page, |v| v["type"] == "pet_strip" && v["key"] == "1").await;
    assert_eq!(
        (&first["shown"], &first["cell"], &first["play"]),
        (&json!("sleeping"), &json!([96, 96]), &json!("rest")),
        "{first}"
    );
    assert_eq!(first["ms"].as_array().map(Vec::len), first["frames"].as_u64().map(|n| n as usize));
    assert!(first["data"].as_str().is_some_and(|d| d.starts_with("iVBORw0KGgo")), "a PNG: {first}");
    // Once drawn it is kept, and a face that has it is not sent it again.
    say(&mut page, ask("anar", "2", &first["hash"])).await;
    let again = until(&mut page, |v| v["type"] == "pet_strip" && v["key"] == "2").await;
    assert_eq!((&again["hash"], &again["data"]), (&first["hash"], &Value::Null));
    // A state the pack has not is another's; one nobody looked at is not drawn.
    say(&mut page, ask("my-cat", "3", &Value::Null)).await;
    assert_eq!(until(&mut page, |v| v["key"] == "3").await["shown"], "idle");
    say(&mut page, ask("new-one", "4", &Value::Null)).await;
    let refused = until(&mut page, |v| v["key"] == "4").await;
    assert!(refused["error"].as_str().is_some_and(|e| e.contains("look at what it holds first")), "{refused}");

    say(&mut page, json!({"type": "pet_import", "path": own})).await;
    let shown = until(&mut page, |v| v["type"] == "pet_shown").await;
    assert!(shown["error"].as_str().is_some_and(|e| e.contains("Only the window")), "{shown}");
    say(&mut page, json!({"type": "pet_remove", "id": "my-cat"})).await;
    let kept = until(&mut page, |v| v["type"] == "pets").await;
    assert!(kept["error"].is_string() && kept["items"].as_array().map(Vec::len) == Some(5), "{kept}");

    // The work is said to every face once one asked for the characters, and at once to one that comes later.
    let mut late = self::page(&url).await;
    say(&mut late, json!({"type": "pets"})).await;
    let now = until(&mut late, |v| v["type"] == "pet_now").await;
    assert_eq!(now["state"], "idle", "{now}");
}

/// A model that, asked "write NAME", writes NAME, and says "Done." after the call's result.
struct Writes;

impl wiremock::Respond for Writes {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let event = match last["content"].as_str().unwrap_or("").split_once("write ") {
            Some((_, name)) if last["role"] == "user" => {
                let args = json!({"path": name.trim(), "content": "hi\n"}).to_string();
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "w1", "function":
                       {"name": "write_file", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
            }
            _ => json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}),
        };
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

#[tokio::test]
async fn a_turn_of_the_session_itself_is_said_as_it_asks_and_ends_and_no_more_once_it_was_seen() {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Writes).mount(&gateway).await;
    let (home, folder) = setting_up();
    let (_child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let mut page = page(&url).await;
    until(&mut page, |v| v["type"] == "state").await;
    let now = |state: &'static str| move |v: &Value| v["type"] == "pet_now" && v["state"] == state;
    say(&mut page, json!({"type": "pets"})).await;
    until(&mut page, now("idle")).await;

    // The driver's own messages of a real turn, not ones written for the test: its question is said at once.
    say(&mut page, json!({"type": "send", "text": "write no.txt"})).await;
    let ask = until(&mut page, |v| v["type"] == "ask").await;
    assert_eq!(until(&mut page, now("asks")).await["count"], 1);
    say(&mut page, json!({"type": "answer", "id": ask["id"], "answer": "no"})).await;
    // Answered, the turn goes on to its end, and that it ended well is said until the person saw it.
    let done = until(&mut page, now("done")).await;
    assert!(done["since"].as_u64().is_some_and(|ms| ms > 0), "{done}");
    say(&mut page, json!({"type": "pet_seen"})).await;
    until(&mut page, now("idle")).await;
    assert!(!folder.path().join("no.txt").exists());
}

#[test]
fn a_character_is_made_checked_brought_in_chosen_and_taken_away_on_the_command_line() {
    let (home, folder) = setting_up();
    let run = |words: &[&str]| {
        let out = program(home.path()).args(words).stdin(std::process::Stdio::null()).output().expect("runs");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let own = folder.path().join("my-cat");
    let at = own.to_str().expect("text");
    assert_eq!(run(&["pet", "new", at]).0, Some(0));
    let (code, said, _) = run(&["pet", "check", at]);
    assert!(code == Some(0) && said.contains("No fault was found") && said.contains("sha256"), "{said}");
    // With nobody to ask nothing is brought in unless it was said that it may be.
    let (code, said, why) = run(&["pet", "import", at]);
    assert!(code == Some(1) && said.contains("my-cat") && why.contains("--yes"), "{said}{why}");
    assert_eq!(run(&["pet", "use", "my-cat"]).0, Some(1));
    assert_eq!(run(&["pet", "import", at, "--yes"]).0, Some(0));
    assert_eq!(run(&["pet", "use", "my-cat"]).0, Some(0));
    let settings = std::fs::read_to_string(home.path().join("config").join("settings.json")).expect("read");
    assert!(settings.contains("\"pet.character\": \"my-cat\""), "{settings}");
    let (_, listed, _) = run(&["pet", "list"]);
    assert!(listed.lines().any(|l| l.starts_with("* my-cat")), "{listed}");
    assert_eq!(run(&["pet", "remove", "anar"]).0, Some(1));
    assert_eq!(run(&["pet", "remove", "my-cat"]).0, Some(0));
    let (_, listed, _) = run(&["pet", "list"]);
    assert!(listed.contains("my-cat, is not here: anar is shown"), "{listed}");
    // The person's own folder is as it was, and every fault is said with its place.
    std::fs::write(own.join("idle").join("1.svg"), "<svg><script/></svg>").expect("written");
    let (code, _, why) = run(&["pet", "check", at]);
    assert!(code == Some(1) && why.contains("idle/1.svg: Line 1"), "{why}");
}

#[test]
fn a_hostile_character_is_refused_with_its_fault_and_harms_nothing() {
    let (home, folder) = setting_up();
    let own = folder.path().join("my-cat");
    let at = own.to_str().expect("text");
    let run = |words: &[&str]| {
        let out = program(home.path()).args(words).stdin(std::process::Stdio::null()).output().expect("runs");
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    assert_eq!(run(&["pet", "new", at]).0, Some(0));
    let art = own.join("idle").join("1.svg");
    let good = std::fs::read_to_string(&art).expect("read");
    // Drawings that would be millions of shapes, run something, or name a file.
    let mut many = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"><g id=\"a0\"><path d=\"M0 0h1\"/></g>");
    for i in 1..20 {
        many.push_str(&format!("<g id=\"a{i}\">{}</g>", format!("<use href=\"#a{}\"/>", i - 1).repeat(8)));
    }
    many.push_str("</svg>");
    let around = |inside: &str| format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{inside}</svg>");
    for bad in [
        many,
        around("<g id=\"a\"><use href=\"#a\"/></g>"),
        around("<image href=\"file:///etc/passwd\"/>"),
        around("<rect onload=\"x()\"/>"),
        "<!DOCTYPE svg [<!ENTITY a \"b\">]><svg/>".to_string(),
        "<svg".to_string(),
    ] {
        std::fs::write(&art, &bad).expect("written");
        let (code, why) = run(&["pet", "import", at, "--yes"]);
        assert!(code == Some(1) && why.contains("idle/1.svg"), "{}: {why}", &bad[..bad.len().min(80)]);
    }
    std::fs::write(&art, good).expect("written");
    // A picture that says it is far larger than its bytes: refused by what it says, before any of it is unpacked.
    let png = image_of_60000();
    std::fs::write(own.join("idle").join("big.png"), png).expect("written");
    let json = std::fs::read_to_string(own.join("pet.json")).expect("read");
    std::fs::write(own.join("pet.json"), json.replacen("idle/1.svg", "idle/big.png", 1)).expect("written");
    let (code, why) = run(&["pet", "import", at, "--yes"]);
    assert!(code == Some(1) && why.contains("idle/big.png"), "{why}");
    assert!(!home.path().join("data").join("pets").join("my-cat").exists());
}

/// The beginning of a PNG of 60000 by 60000, with no picture after it.
fn image_of_60000() -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    out.extend(60_000_u32.to_be_bytes());
    out.extend(60_000_u32.to_be_bytes());
    out.extend([8, 6, 0, 0, 0]);
    out.extend([0; 4]);
    out
}
