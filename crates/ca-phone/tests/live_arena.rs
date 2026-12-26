//! The app's engine against a real Arena, asked for by hand and by nobody else: it spends the credit of the key it is
//! given, and leaves one chat in that account, as a key cannot delete one. The same chat is used each time.
//!
//! `LIVE_ARENA=/a/file.json cargo test -p ca-phone --test live_arena live -- --ignored --exact`, where the file has
//!
//! - `url`; its gateway is `gateway.` before the same name;
//! - `address` when the name resolves nowhere here, `ca` (a PEM file) when the Arena has a CA of its own, else `certs`,
//!   the folders of the system's certificates (`["/etc/ssl/certs"]`);
//! - `key`: one made for this, and `sign_out: true` when it is to be taken back at the end;
//! - `model` when it is not to be the first that Arena offers.
//!
//! Not in it: that a key is made with its limits, which takes a password, and that the computer takes in at its next
//! turn what the phone wrote.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ca_arena::ArenaClient;
use ca_arena::chats::{Append, NewChat, SyncMessage, SyncRead};
use ca_net::way::{self, System, Way};
use ca_phone::{Engine, Zeroizing};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject as _;
use serde_json::{Value, json};

#[path = "stand_in/shell.rs"]
mod shell;
#[path = "stand_in/arena.rs"]
mod stand_in;
use shell::StandIn;

/// A model may think for a while.
const LONG: Duration = Duration::from_secs(300);
/// The one chat of all runs is found by it.
const REFERENCE: &str = "code-arena-phone-live-test";

/// Asked for by the variable; without it the test says so and does nothing.
#[test]
#[ignore = "asks a real Arena and spends credit: run by hand with LIVE_ARENA"]
fn live() {
    let Ok(file) = std::env::var("LIVE_ARENA") else {
        return println!("Skipped: LIVE_ARENA names no file. See the head of this one.");
    };
    steps(&serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap());
}

/// The steps themselves, tried against the stand-in: they are not to be found wrong on somebody's credit.
#[test]
#[ignore = "NEEDS the one list (list.rs): until it is there no line of the page's reaches a chat of Arena's"]
fn the_same_steps_against_the_stand_in() {
    let arena = stand_in::Arena::with("other-ca-arena", &["other-ca"], 0);
    arena.give_key("own", "sk-for-the-test");
    let ca = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs/other-ca.pem");
    let told = json!({
        "url": arena.url(), "address": arena.at.ip(), "ca": ca, "key": "sk-for-the-test", "sign_out": true,
    });
    steps(&told);
    assert!(arena.world().keys[0].revoked);
}

/// Another program of the same person's, as the computer is: it speaks to Arena by itself.
struct Computer {
    runtime: tokio::runtime::Runtime,
    arena: ArenaClient,
    chat: String,
    run: String,
}

impl Computer {
    fn new(told: &Value, run: &str) -> Computer {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let text = |k: &str| told[k].as_str();
        let url = text("url").unwrap();
        let host = url.strip_prefix("https://").unwrap().split([':', '/']).next().unwrap().to_string();
        let way = Way {
            system: System::Own,
            ca: text("ca").map(|f| std::fs::read(f).unwrap()),
            addresses: text("address").map(|a| (host, a.parse().unwrap())).into_iter().collect(),
        };
        let key = ca_core::Secret::new(text("key").unwrap());
        let arena = ArenaClient::with_client(url, Some(key), way::client_for(&way).unwrap());
        let new = NewChat {
            reference: REFERENCE.into(),
            place: "Phone".into(),
            model: text("model").map(str::to_string),
            title: Some("Code Arena: the phone's live test".into()),
            project: None,
        };
        let chat = runtime.block_on(arena.make_chat(&new)).unwrap().id;
        // Made twice it is the same one.
        assert_eq!(runtime.block_on(arena.make_chat(&new)).unwrap().id, chat);
        Computer { runtime, arena, chat, run: run.into() }
    }

    fn read(&self) -> SyncRead {
        self.runtime.block_on(self.arena.read_chat(&self.chat, None, None, 500)).unwrap().expect("nobody answers in it")
    }

    /// Its messages, after what is there.
    fn write(&self, name: &str, messages: &[Value]) {
        let parent = self.read().messages.last().and_then(|m| m.id.clone());
        let messages: Vec<SyncMessage> = messages
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let mut m = SyncMessage::lenient(m).unwrap();
                m.reference = Some(format!("{}:{name}:{i}", self.run));
                m
            })
            .collect();
        let went = self.arena.append(&self.chat, parent.as_deref(), false, &messages, None);
        assert!(matches!(self.runtime.block_on(went).unwrap(), Append::Done(_)));
    }

    fn hold(&self, on: bool) {
        if on {
            assert!(self.runtime.block_on(self.arena.hold_turn(&self.chat)).unwrap());
        } else {
            self.runtime.block_on(self.arena.end_turn(&self.chat)).unwrap();
        }
    }
}

struct Phone {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
}

impl Phone {
    fn page(&self, m: &Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    fn shell(&self, m: &Value, secret: Option<&str>) {
        self.engine.shell(m.to_string().as_bytes(), secret.map(|s| Zeroizing::new(s.as_bytes().to_vec())));
    }

    /// The first line for the page that `is` holds for.
    fn wait(&self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + LONG;
        loop {
            let pages = self.shell.pages();
            if let Some(m) = pages.iter().find(|m| is(m)) {
                return m.clone();
            }
            assert!(Instant::now() < until, "{what} did not come: {pages:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The question asked, and the text of its answer once Arena has both.
    fn ask(&self, row: &str, key: &str, text: &str) -> String {
        self.shell.forget();
        self.page(&json!({"type": "phone_send", "row": row, "text": text, "key": key, "when": "after"}));
        self.wait("the end of the answer", |m| m["type"] == "turn_end" && m["row"] == row);
        let state = self.wait("how it stands", |m| {
            m["type"] == "arena_state" && m["state"] != "asked" && m["state"] != "answering"
        });
        assert_eq!(state["state"], "idle", "{state}");
        let pages = self.shell.pages();
        pages.iter().filter(|m| m["type"] == "text" && m["row"] == row).filter_map(|m| m["delta"].as_str()).collect()
    }
}

fn steps(told: &Value) {
    let run = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis().to_string();
    let computer = Computer::new(told, &run);
    let row = format!("c:{}", computer.chat);
    // What it did with its tools: the gateway is to take it as text, as the phone offers no tool.
    let call = json!({"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"stock.txt\"}"}});
    computer.write(
        "work",
        &[
            json!({"role": "user", "content": "How many apples are in stock.txt?"}),
            json!({"role": "assistant", "content": "", "toolCalls": [call]}),
            json!({"role": "tool", "toolCallId": "call_1", "name": "read_file", "content": "apples: 41"}),
            json!({"role": "assistant", "content": "There are 41 apples."}),
        ],
    );

    // Signed in with the key. A CA of its own is shown first, and is the one the file says.
    let folder = tempfile::tempdir().unwrap();
    let certs = told.get("certs").filter(|c| c.is_array()).cloned().unwrap_or(json!([]));
    let setup = json!({"folder": folder.path(), "certs": certs, "name": "Live test", "app": "2.13.0", "android": "16"});
    let shell = StandIn::new();
    let engine = Arc::new(Engine::start(setup.to_string().as_bytes(), shell.clone()).unwrap());
    shell.give_to(&engine);
    shell.say_keys(&engine);
    let p = Phone { engine, shell };
    p.shell(&json!({"type": "shell_key", "url": told["url"], "address": told["address"]}), told["key"].as_str());
    let first = p.shell.shell(|m| m["type"] == "show_ca" || m["type"] == "show_signin" && m["state"] != "working");
    if first["type"] == "show_ca" {
        let ca = CertificateDer::from_pem_file(told["ca"].as_str().expect("a CA nobody named")).unwrap();
        let sha256 = ring::digest::digest(&ring::digest::SHA256, &ca);
        let sha256: String = sha256.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(first["sha256"], sha256);
        p.shell(&json!({"type": "shell_ca", "sha256": sha256, "trust": true}), None);
    }
    let signed = p.shell.shell(|m| m["type"] == "show_signin" && (m["state"] == "done" || m["state"] == "failed"));
    assert_eq!(signed["state"], "done", "{signed}");

    // The list has the chat, and the thread its messages.
    p.page(&json!({"type": "phone_list"}));
    p.wait("the chat in the list", |m| {
        m["type"] == "phone_list" && m["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["row"] == row))
    });
    p.page(&json!({"type": "phone_follow", "row": row, "n": 7}));
    p.wait("the chat followed", |m| m["type"] == "phone_follow" && m["row"] == row);
    p.page(&json!({"type": "phone_thread", "row": row, "n": 8}));
    let thread = p.wait("its thread", |m| m["type"] == "phone_thread" && m["row"] == row);
    assert!(thread["messages"].to_string().contains("There are 41 apples."), "{thread}");
    p.page(&json!({"type": "arena_models", "n": 9}));
    let models = p.wait("the models", |m| m["type"] == "arena_models");
    let model = told["model"].as_str().or_else(|| models["models"][0]["id"].as_str()).expect("Arena offers a model");
    p.page(&json!({"type": "arena_model", "row": row, "model": model}));

    // Gone on with, and Arena has both, once each and whole.
    let before = computer.read().messages.len();
    let question = "Say in one short sentence how many apples there were.";
    let answer = p.ask(&row, &format!("{run}-1"), question);
    let now = computer.read().messages;
    assert_eq!(now.len(), before + 2);
    let of = |i: usize| (now[i].role.as_str(), now[i].text(), now[i].status.clone());
    assert_eq!(of(before), ("user", question.to_string(), None));
    assert_eq!(of(before + 1), ("assistant", answer.clone(), None));
    assert!(!answer.trim().is_empty());

    // The computer wrote meanwhile: its words are before the phone's.
    computer.write(
        "meanwhile",
        &[
            json!({"role": "user", "content": "Two were eaten."}),
            json!({"role": "assistant", "content": "Then 39 are left."}),
        ],
    );
    p.ask(&row, &format!("{run}-2"), "Say the number that is left, and nothing else.");
    let now = computer.read().messages;
    let said: Vec<String> = now[now.len() - 4..].iter().map(SyncMessage::text).collect();
    assert_eq!(said[..3], ["Two were eaten.", "Then 39 are left.", "Say the number that is left, and nothing else."]);

    // The computer works in it: nothing is added, and it goes when the person says so again.
    computer.hold(true);
    p.shell.forget();
    let words = "Say good night in two words.";
    p.page(&json!({"type": "phone_send", "row": row, "text": words, "key": format!("{run}-3"), "when": "after"}));
    let is = |state: &'static str| move |m: &Value| m["type"] == "arena_state" && m["state"] == state;
    p.wait("that the computer has it", is("held"));
    assert_eq!(computer.read().messages.len(), now.len());
    computer.hold(false);
    p.shell(&json!({"type": "shell_front", "front": true}), None);
    p.wait("that it can go", is("not_sent"));
    p.page(&json!({"type": "arena_again", "row": row}));
    p.wait("the end of the last answer", |m| m["type"] == "turn_end");
    p.wait("that Arena has it", is("idle"));
    let then = computer.read().messages;
    assert_eq!((then.len(), then[now.len()].text()), (now.len() + 2, words.to_string()));

    if told["sign_out"] == true {
        p.shell.forget();
        p.shell(&json!({"type": "shell_forget", "what": "arena"}), None);
        let out = p.shell.shell(|m| m["type"] == "show_signin" && m["state"] == "ready");
        assert_eq!(out["text"], ca_phone::words::arena::SIGNED_OUT);
    }
}
