//! Phones without a door, for tests alone and in a debug build alone: a folder of data that holds `phone/bare` (which
//! nothing of ours writes) has the program take phones' lines over its input, so that what a phone may read can be tried
//! before there is a way in. No port is opened. In and out, one JSON object a line:
//!
//! - `{"line": 1, "rights": ["look"]}`: phone 1 signed in, or may do this from now on. With `name`, `id`, and as base64
//!   its key `yes`, the line's `nonce` and the `computer`'s hash, as the door would know them;
//! - `{"line": 1, "gone": true}`: its line ended;
//! - `{"line": 1, "m": {...}}`: what it says, and what it is told. What it says is let through as the door does it;
//! - `{"line": 1, "stuck": true}`: it takes nothing any more, until `false`;
//! - `{"lender": 1, "m": {...}}`: what a program that lends its session says, from its first `lend_session` on, and
//!   what it is told; `{"lender": 1, "gone": true}`, either way: its line ended.
//!
//! `phone/bare` may hold `{"driver": ["PROGRAM", "ARGUMENT", ...]}`: that is begun in the place of a driver of the
//! process' own, with that one's arguments after its own.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_core::Paths;
use ca_phone::wire::names::Right;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{Event, Lends, Out, Tells, Who};
use crate::phone::passes;

struct Bare {
    line: u64,
    to: Sender<String>,
    stuck: Arc<AtomicBool>,
}

impl Out for Bare {
    fn say(&self, line: Arc<str>) -> bool {
        !self.stuck.load(Ordering::SeqCst) && self.to.send(format!("{{\"line\":{},\"m\":{line}}}", self.line)).is_ok()
    }

    fn end(&self, why: &'static str) {
        let bye = json!({"line": self.line, "m": {"type": "phone_bye", "why": why}});
        let _ = self.to.send(bye.to_string());
    }
}

/// Says that a lender was let go, once nothing speaks to it any more.
struct Ends(u64, Sender<String>);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.1.send(json!({"lender": self.0, "gone": true}).to_string());
    }
}

/// A fault in the desk, for the test of what comes after one: once for each time the file is put there.
pub fn fault(paths: &Paths, m: &Value) {
    if m["title"] == "a fault for a test"
        && std::fs::remove_file(paths.data.join(crate::phone::FOLDER).join("fault")).is_ok()
    {
        panic!("a fault for a test");
    }
}

/// Waits until the desk has taken what was sent there: what comes over the other way is heard after it, in the order of
/// the lines.
fn taken<T>(to: &mpsc::Sender<T>) {
    while to.capacity() < to.max_capacity() && !to.is_closed() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn who(v: &Value) -> Who {
    let bytes = |k: &str| STANDARD.decode(v[k].as_str().unwrap_or("")).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Who {
        id: text("id"),
        name: text("name"),
        yes: bytes("yes"),
        nonce: bytes("nonce").try_into().unwrap_or_default(),
        computer: bytes("computer").try_into().unwrap_or_default(),
    }
}

/// Its exit code; none where no such phones are wanted.
pub fn run(paths: &Paths) -> Option<i32> {
    let held = std::fs::read(paths.data.join(crate::phone::FOLDER).join("bare")).ok()?;
    let held: Value = serde_json::from_slice(&held).unwrap_or_default();
    let driver = held["driver"].as_array();
    let driver = driver.map(|d| d.iter().filter_map(|a| a.as_str().map(str::to_string)).collect::<Vec<_>>());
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
    let (lends, lent) = mpsc::channel(16);
    let lender = lends.clone();
    std::thread::spawn(move || {
        let mut rights: HashMap<u64, Right> = HashMap::new();
        let stuck: Mutex<HashMap<u64, Arc<AtomicBool>>> = Mutex::default();
        let is_stuck = |line: u64| stuck.lock().unwrap_or_else(|e| e.into_inner()).entry(line).or_default().clone();
        let mut lenders: HashSet<u64> = HashSet::new();
        for line in std::io::stdin().lock().lines() {
            let Some(v) = line.ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()) else { return };
            // Above those of the process' own drivers.
            if let Some(n) = v["lender"].as_u64() {
                taken(&event);
                let number = n + (1 << 32);
                if v["gone"] == true {
                    lenders.remove(&n);
                    let _ = lender.blocking_send(Lends::Gone(number));
                    continue;
                }
                if lenders.insert(n) {
                    let (to, ends) = (to.clone(), Ends(n, to.clone()));
                    let tells: Tells = Box::new(move |m| {
                        let _ends = &ends;
                        to.send(format!("{{\"lender\":{n},\"m\":{m}}}")).is_ok()
                    });
                    let _ = lender.blocking_send(Lends::In(number, tells));
                }
                let _ = lender.blocking_send(Lends::Said(number, v["m"].clone()));
                continue;
            }
            let Some(line) = v["line"].as_u64() else { return };
            if let Some(it) = v["stuck"].as_bool() {
                is_stuck(line).store(it, Ordering::SeqCst);
                continue;
            }
            let phone = || Box::new(Bare { line, to: to.clone(), stuck: is_stuck(line) });
            let e = if let Some(names) = v["rights"].as_array() {
                let right = Right::of(names.iter().filter_map(Value::as_str));
                match rights.insert(line, right) {
                    None => Event::In(line, who(&v), right, phone()),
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
            taken(&lender);
            if event.blocking_send(e).is_err() {
                return;
            }
        }
    });
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(super::desk(paths.clone(), events, (lends, lent), driver));
    });
    let _ = says.join();
    Some(0)
}
