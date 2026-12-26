//! The app without its Java: the real engine with the bridge on standard input and output, a line a call, and the
//! stand-in shell's keystore. `scripts/ui/phone-shell.mjs` starts it and gives a browser what is for the page, so the
//! app's screens can be used on a computer against the real `code-arena phone serve`.
//!
//! ```text
//! cargo build -p ca-phone --example phone-bridge       (as tests are built; never with --release)
//! phone-bridge FOLDER [--name NAME] [--certs FOLDER]...
//! ```
//!
//! `FOLDER/engine` is the engine's folder and `FOLDER/keystore` has the two keys for trying out, so a phone that was
//! paired is the same one when the program is started again. With no `--certs` it trusts no certificate of the system's
//! and looks for no newer version.
//!
//! In, one JSON object a line; each is one call of the shell's:
//!
//! | line | what |
//! |---|---|
//! | `{"call": "page", "line": {...}}` | a line of the page's, for `Engine::page` and nothing else. As a text (`"line": "{...}"`) it is given on as it stands, so that what is no message can be tried too |
//! | `{"call": "shell", "line": {...}, "secret": "..."}` | a line of the shell's own; `secret`, if there is one, beside it |
//! | `{"call": "press", "sheet": 4, "press": "allow"}` | the person presses on sheet 4: the stand-in shell notes an Allow, which its own check asks for before a yes is signed, and says `shell_sheet`. An Allow said with `shell` alone gets no signature |
//! | `{"call": "stop"}` | the end, as is the end of the input |
//!
//! Out, one a line:
//!
//! | line | what |
//! |---|---|
//! | `{"call": "started"}` | first: the keys were said, and calls are taken |
//! | `{"call": "toPage", "lines": ["{...}", ...]}` | lines for the page, each as a text without its line end |
//! | `{"call": "toShell", "line": {...}}` | one for the shell |
//! | `{"call": "sign", "key": "who", "sheet": 0}` | the keystore was asked; the answer is given by itself |
//! | `{"call": "wrong", "why": "..."}` | a line of the input that is no call. It did nothing |
//!
//! What a page of a browser sends must go in as `page` and never as another call: that is what the app's own page can
//! do, and the engine takes no yes from it.
// An example is a program with arguments and a console, which the engine is not.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]
// A test takes this file in for `run`.
#![allow(dead_code)]

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ca_phone::{Engine, Key, Shell, Zeroizing};
use serde_json::{Value, json};

#[path = "../tests/stand_in/shell.rs"]
mod shell;
use shell::StandIn;

/// The four callbacks written out; the two of the keystore answered by the stand-in.
struct Bridge<W> {
    out: Mutex<W>,
    keystore: Arc<StandIn>,
}

impl<W: Write> Bridge<W> {
    fn write(&self, m: &Value) {
        let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
        // Nobody reads any more: the input ends too, and with it this program.
        let _ = writeln!(out, "{m}").and_then(|()| out.flush());
    }
}

impl<W: Write + Send + 'static> Shell for Bridge<W> {
    fn to_page(&self, lines: &str) {
        self.write(&json!({"call": "toPage", "lines": lines.lines().collect::<Vec<_>>()}));
    }

    fn to_shell(&self, line: &str) {
        let line = serde_json::from_str::<Value>(line).unwrap();
        // Before it is written: an Allow counts for the sheet that is drawn.
        self.keystore.drawn(&line);
        self.write(&json!({"call": "toShell", "line": line}));
    }

    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]) {
        self.write(&json!({"call": "sign", "key": key.name(), "sheet": sheet}));
        self.keystore.sign(ask, key, sheet, text);
    }

    fn wrap(&self, ask: u64, open: bool, bytes: &[u8]) {
        self.keystore.wrap(ask, open, bytes);
    }
}

/// How the phone is set up.
pub struct Phone {
    pub folder: PathBuf,
    pub name: String,
    pub certs: Vec<PathBuf>,
}

/// Runs the engine until the input ends or says so.
pub fn run(phone: &Phone, input: impl BufRead, out: impl Write + Send + 'static) {
    let keystore = StandIn::kept(&phone.folder.join("keystore"));
    let bridge = Arc::new(Bridge { out: Mutex::new(out), keystore: keystore.clone() });
    let setup = json!({
        "folder": phone.folder.join("engine"), "certs": phone.certs, "name": phone.name,
        "app": env!("CARGO_PKG_VERSION"), "android": "none",
    });
    let engine = Arc::new(Engine::start(setup.to_string().as_bytes(), bridge.clone()).unwrap());
    keystore.give_to(&engine);
    keystore.say_keys(&engine);
    bridge.write(&json!({"call": "started"}));
    for line in input.lines().map_while(Result::ok) {
        let call: Value = serde_json::from_str(&line).unwrap_or_default();
        let said = match &call["line"] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        match call["call"].as_str() {
            Some("page") => engine.page(said.as_bytes()),
            Some("shell") => {
                let secret = call["secret"].as_str().map(|s| Zeroizing::new(s.as_bytes().to_vec()));
                engine.shell(said.as_bytes(), secret);
            }
            Some("press") => match (call["sheet"].as_u64(), call["press"].as_str()) {
                (Some(sheet), Some(press)) => keystore.press(&engine, sheet, press),
                _ => bridge.write(&json!({"call": "wrong", "why": "press needs a sheet's number and a press"})),
            },
            Some("stop") => break,
            _ => bridge.write(&json!({"call": "wrong", "why": "not a call of this bridge"})),
        }
    }
}

fn main() {
    let (mut folder, mut name, mut certs) = (None, "This computer's browser".to_string(), Vec::new());
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        match word.as_str() {
            "--name" => name = words.next().unwrap(),
            "--certs" => certs.push(words.next().unwrap().into()),
            _ if folder.is_none() && !word.starts_with('-') => folder = Some(Path::new(&word).to_path_buf()),
            _ => folder = None,
        }
    }
    let Some(folder) = folder else {
        eprintln!("phone-bridge FOLDER [--name NAME] [--certs FOLDER]...");
        std::process::exit(2);
    };
    run(&Phone { folder, name, certs }, std::io::stdin().lock(), std::io::stdout());
}
