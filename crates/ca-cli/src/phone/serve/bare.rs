//! Phones without a door, for tests alone and in a debug build alone: a folder of data that holds `phone/bare` (which
//! nothing of ours writes) has the program take phones' lines over its input, so that what a phone may read can be tried
//! before there is a way in. No port is opened. In and out, one JSON object a line:
//!
//! - `{"line": 1, "rights": ["look"]}`: phone 1 signed in, or may do this from now on;
//! - `{"line": 1, "gone": true}`: its line ended;
//! - `{"line": 1, "m": {...}}`: what it says, and what it is told. What it says is let through as the door does it.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use ca_core::Paths;
use ca_phone::wire::names::Right;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{Event, Out};
use crate::phone::passes;

struct Bare {
    line: u64,
    to: Sender<String>,
}

impl Out for Bare {
    fn say(&self, line: Arc<str>) -> bool {
        self.to.send(format!("{{\"line\":{},\"m\":{line}}}", self.line)).is_ok()
    }

    fn end(&self, why: &'static str) {
        self.say(json!({"type": "phone_bye", "why": why}).to_string().into());
    }
}

/// Its exit code; none where no such phones are wanted.
pub fn run(paths: &Paths) -> Option<i32> {
    if !paths.data.join(crate::phone::FOLDER).join("bare").is_file() {
        return None;
    }
    let (to, lines) = channel::<String>();
    let says = std::thread::spawn(move || {
        let mut out = std::io::stdout().lock();
        for line in lines {
            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                return;
            }
        }
    });
    let (event, events) = mpsc::channel(16);
    std::thread::spawn(move || {
        let mut rights: HashMap<u64, Right> = HashMap::new();
        for line in std::io::stdin().lock().lines() {
            let Some(v) = line.ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()) else { return };
            let Some(line) = v["line"].as_u64() else { return };
            let phone = || Box::new(Bare { line, to: to.clone() });
            let e = if let Some(names) = v["rights"].as_array() {
                let right = Right::of(names.iter().filter_map(Value::as_str));
                match rights.insert(line, right) {
                    None => Event::In(line, right, phone()),
                    Some(_) => Event::May(line, right),
                }
            } else if v["gone"] == true {
                rights.remove(&line);
                Event::Gone(line)
            } else {
                match passes::for_phone(rights.get(&line).copied().unwrap_or(Right::Nobody), &v["m"]) {
                    Ok((what, m)) => Event::Said(line, what, m),
                    Err(no) => {
                        phone().say(no.told(&v["m"]).to_string().into());
                        continue;
                    }
                }
            };
            if event.blocking_send(e).is_err() {
                return;
            }
        }
    });
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(super::desk(paths.clone(), events));
    });
    let _ = says.join();
    Some(0)
}
