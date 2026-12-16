//! A scripted app for the protocols' tests: the other end of a peer over streams in memory.

use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::peer::{Peer, Wire};

pub struct App {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    out: tokio::io::WriteHalf<tokio::io::DuplexStream>,
}

impl App {
    /// What the client sent next.
    pub async fn next(&mut self) -> Value {
        let l = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("in time")
            .expect("read")
            .expect("a line");
        serde_json::from_str(&l).expect("json")
    }

    /// What the client sent next, which must be `method`.
    pub async fn expect(&mut self, method: &str) -> Value {
        let v = self.next().await;
        assert_eq!(v["method"], method, "{v}");
        v
    }

    /// A line that is not JSON.
    pub async fn out_line(&mut self, line: &str) {
        self.out.write_all(format!("{line}\n").as_bytes()).await.expect("write");
    }

    pub async fn say(&mut self, v: Value) {
        self.out.write_all(format!("{v}\n").as_bytes()).await.expect("write");
    }

    /// Answers request `asked` with `result`.
    pub async fn answer(&mut self, asked: &Value, result: Value) {
        let mut v = serde_json::json!({"id": asked["id"], "result": result});
        if asked.get("jsonrpc").is_some() {
            v["jsonrpc"] = "2.0".into();
        }
        self.say(v).await;
    }
}

pub fn pair(wire: Wire) -> (Peer, App) {
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    let (r, w) = tokio::io::split(ours);
    let (ar, aw) = tokio::io::split(theirs);
    (Peer::over("fake", r, w, wire), App { lines: BufReader::new(ar).lines(), out: aw })
}
