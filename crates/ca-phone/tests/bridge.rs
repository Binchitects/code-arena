//! `examples/phone-bridge.rs`, by its own `run`: a line a call, each taken where it says and nowhere else.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};

use serde_json::{Value, json};

#[path = "../examples/phone-bridge.rs"]
mod bridge;
#[path = "stand_in/computer.rs"]
mod computer;
use computer::Computer;

struct Running {
    to: PipeWriter,
    from: BufReader<PipeReader>,
    ends: std::thread::JoinHandle<()>,
}

impl Running {
    fn on(folder: &std::path::Path) -> Running {
        let ((input, to), (from, out)) = (std::io::pipe().unwrap(), std::io::pipe().unwrap());
        let phone = bridge::Phone { folder: folder.into(), name: "A browser".into(), certs: vec![] };
        let ends = std::thread::spawn(move || bridge::run(&phone, BufReader::new(input), out));
        let mut running = Running { to, from: BufReader::new(from), ends };
        running.reads(|m| m["call"] == "started");
        running
    }

    fn says(&mut self, m: Value) {
        writeln!(self.to, "{m}").unwrap();
    }

    /// The next line `is` holds for; those before it are passed over. The end of the output ends the wait.
    fn reads(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let mut line = String::new();
            assert!(self.from.read_line(&mut line).unwrap() > 0, "it ended");
            let m = serde_json::from_str(&line).unwrap();
            if is(&m) {
                return m;
            }
        }
    }

    fn page(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        let lines = |m: &Value| -> Vec<Value> {
            let lines = m["lines"].as_array().into_iter().flatten();
            lines.map(|l| serde_json::from_str(l.as_str().unwrap()).unwrap()).collect()
        };
        let m = self.reads(|m| m["call"] == "toPage" && lines(m).iter().any(&is));
        lines(&m).into_iter().find(is).unwrap()
    }

    fn ends(self) {
        let Running { to, ends, from } = self;
        drop(to);
        ends.join().unwrap();
        drop(from);
    }
}

#[test]
fn a_browser_is_paired_through_it_and_is_the_same_phone_after_a_start() {
    let (dir, c) = (tempfile::tempdir().unwrap(), Computer::start());
    let mut b = Running::on(dir.path());
    b.says(json!({"call": "shell", "line": {"type": "shell_front", "front": true}}));
    b.says(json!({"call": "shell", "line": {"type": "shell_code", "text": c.code()}}));
    let sheet = b.reads(|m| m["line"]["type"] == "show_sheet")["line"]["sheet"].clone();
    // The page's lines are the page's, whatever they say.
    b.says(json!({"call": "page", "line": {"type": "shell_sheet", "sheet": sheet, "press": "allow"}}));
    b.says(json!({"call": "page", "line": "not json"}));
    b.says(json!({"call": "yes"}));
    b.reads(|m| m["call"] == "wrong");
    assert_eq!(c.connections(), 0);
    b.says(json!({"call": "press", "sheet": sheet, "press": "allow"}));
    assert_eq!(b.reads(|m| m["call"] == "sign"), json!({"call": "sign", "key": "who", "sheet": 0}));
    b.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false);
    b.ends();
    c.ended(1);

    let mut b = Running::on(dir.path());
    b.says(json!({"call": "shell", "line": {"type": "shell_front", "front": true}}));
    c.signed_in(2);
    b.says(json!({"call": "page", "line": {"type": "page_ready"}}));
    assert_eq!(b.page(|m| m["type"] == "app_state")["computer"]["name"], "SHOP-PC");
    b.ends();
}
