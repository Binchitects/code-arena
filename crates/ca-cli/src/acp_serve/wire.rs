//! The lines of `code-arena acp`, and of `code-arena mcp serve`: JSON-RPC 2.0, one message a line, each way. What comes
//! in is read with a bound on a line's length and sorted into requests, notices and answers; what goes out is written
//! by a thread of its own, so a client that reads slowly never holds a turn.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// The longest line read, in bytes: a prompt with several pictures fits in it. A longer one is passed over to its end
/// and answered with an error, so that a client gone wrong cannot fill the memory.
pub const MOST_LINE: usize = 64 * 1024 * 1024;

/// JSON-RPC's own errors, and the protocol's for an agent the person has not signed in to.
pub const PARSE: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const NO_METHOD: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL: i64 = -32603;
pub const AUTH_REQUIRED: i64 = -32000;

/// A line of the client's.
#[derive(Debug, PartialEq)]
pub enum Line {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notice {
        method: String,
        params: Value,
    },
    Answer {
        id: Value,
        result: Result<Value, Value>,
    },
    /// Not a message: the error that is answered, and the id it had, if it could be read.
    Bad {
        id: Value,
        code: i64,
        why: String,
    },
}

/// What a line's bytes say (none: an empty line).
pub fn sort(bytes: &[u8]) -> Option<Line> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let bad = |id: Value, code, why: &str| Some(Line::Bad { id, code, why: why.to_string() });
    let Ok(mut v) = serde_json::from_slice::<Value>(bytes) else {
        return bad(Value::Null, PARSE, "The line is not JSON.");
    };
    if !v.is_object() {
        return bad(Value::Null, INVALID_REQUEST, "A message is one JSON object on a line.");
    }
    let has_id = v.get("id").is_some();
    let id = v["id"].take();
    if !matches!(id, Value::Null | Value::String(_) | Value::Number(_)) {
        return bad(Value::Null, INVALID_REQUEST, "An id is a string or a number.");
    }
    let params = v["params"].take();
    match v["method"].take() {
        Value::String(method) if has_id => Some(Line::Request { id, method, params }),
        Value::String(method) => Some(Line::Notice { method, params }),
        Value::Null if has_id && v.get("result").is_some() => Some(Line::Answer { id, result: Ok(v["result"].take()) }),
        Value::Null if has_id && v.get("error").is_some() => Some(Line::Answer { id, result: Err(v["error"].take()) }),
        _ => bad(id, INVALID_REQUEST, "The message has no method, and is no answer."),
    }
}

/// One line of at most `most` bytes, without its end. `Ok(None)`: the input ended. `Ok(Some(None))`: the line was
/// longer, and was passed over to its end.
fn bounded(input: &mut impl BufRead, most: usize) -> std::io::Result<Option<Option<Vec<u8>>>> {
    let mut line = Vec::new();
    let (mut any, mut long) = (false, false);
    loop {
        let chunk = match input.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(any.then_some((!long).then_some(line)));
        }
        any = true;
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        if !long && line.len() + part.len() > most {
            long = true;
            line = Vec::new();
        }
        if !long {
            line.extend_from_slice(part);
        }
        let used = end.map_or(chunk.len(), |e| e + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(Some((!long).then_some(line)));
        }
    }
}

/// Every line of `input`, sorted, until it ends or cannot be read (the channel then closes).
pub fn read(mut input: impl BufRead, most: usize, to: mpsc::UnboundedSender<Line>) {
    while let Ok(Some(line)) = bounded(&mut input, most) {
        let said = match line {
            Some(bytes) => sort(&bytes),
            None => Some(Line::Bad {
                id: Value::Null,
                code: INVALID_REQUEST,
                why: format!("The line is longer than {} MB: it was passed over.", most / (1024 * 1024)),
            }),
        };
        if let Some(said) = said
            && to.send(said).is_err()
        {
            return;
        }
    }
}

/// What is said to the client, from any thread, in the order it is said; and the questions put to it.
#[derive(Clone)]
pub struct Out {
    lines: mpsc::UnboundedSender<Option<String>>,
    asked: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next: Arc<AtomicU64>,
}

impl Out {
    /// Writes to `output` from a thread of its own. The receiver hears once when the writing is over: `end` was
    /// called and all was written, or the client reads no more.
    pub fn new(output: impl Write + Send + 'static) -> (Out, mpsc::UnboundedReceiver<()>) {
        let (lines, rx) = mpsc::unbounded_channel();
        let (over, ended) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let _ = write(rx, output);
            let _ = over.send(());
        });
        (Out { lines, asked: Arc::default(), next: Arc::default() }, ended)
    }

    fn say(&self, v: &Value) {
        let _ = self.lines.send(Some(v.to_string()));
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.say(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn error(&self, id: &Value, code: i64, why: &str) {
        self.say(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": why}}));
    }

    fn asked(&self) -> std::sync::MutexGuard<'_, HashMap<u64, oneshot::Sender<Value>>> {
        self.asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Asks the client, and waits for its answer: its result, or null when it answers with an error or is gone. The
    /// question is forgotten when the wait is dropped: an answer that comes later is nobody's.
    pub async fn ask(&self, method: &str, params: Value) -> Value {
        self.put(method, params, None).await
    }

    /// The same, and when the wait is dropped the client is told so with the notice `back`: what it shows its person
    /// would else stay there, to be answered for nothing.
    pub async fn ask_or_take_back(&self, method: &str, params: Value, back: &'static str) -> Value {
        self.put(method, params, Some(back)).await
    }

    async fn put(&self, method: &str, params: Value, back: Option<&'static str>) -> Value {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.asked().insert(n, tx);
        let _forget = Forget { out: self, n, back };
        self.say(&json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params}));
        rx.await.unwrap_or(Value::Null)
    }

    /// The client answered question `id`; an answer to none that waits is passed over.
    pub fn answered(&self, id: &Value, result: Result<Value, Value>) {
        if let Some(n) = id.as_u64()
            && let Some(tx) = self.asked().remove(&n)
        {
            let _ = tx.send(result.unwrap_or(Value::Null));
        }
    }

    /// Nothing more is written after what was said so far.
    pub fn end(&self) {
        let _ = self.lines.send(None);
    }
}

struct Forget<'a> {
    out: &'a Out,
    n: u64,
    back: Option<&'static str>,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        // One that was answered is not among those asked any more.
        let waits = self.out.asked().remove(&self.n).is_some();
        if let Some(back) = self.back.filter(|_| waits) {
            self.out.notify(back, json!({"requestId": self.n, "reason": "No answer is waited for any more."}));
        }
    }
}

/// Lines are flushed whenever none waits.
fn write(mut lines: mpsc::UnboundedReceiver<Option<String>>, output: impl Write) -> std::io::Result<()> {
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, output);
    while let Some(Some(line)) = lines.blocking_recv() {
        out.write_all(line.as_bytes())?;
        out.write_all(b"\n")?;
        if lines.is_empty() {
            out.flush()?;
        }
    }
    out.flush()
}

/// A request that waits for its answer. It is always answered: one dropped (its session ended, or its thread fell) is
/// answered with an error, so that a client never waits for good.
pub struct Reply {
    out: Out,
    id: Option<Value>,
}

impl Reply {
    pub fn new(out: &Out, id: Value) -> Reply {
        Reply { out: out.clone(), id: Some(id) }
    }

    pub fn ok(mut self, result: Value) {
        if let Some(id) = self.id.take() {
            self.out.say(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
        }
    }

    /// Nothing is answered: the client took its request back, and waits for no answer.
    pub fn none(mut self) {
        self.id = None;
    }

    pub fn error(mut self, code: i64, why: &str) {
        if let Some(id) = self.id.take() {
            self.out.error(&id, code, why);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.out.error(&id, INTERNAL, "The session ended before this was answered.");
        }
    }
}

/// How long the last lines are given to go out: a client that keeps the pipe and reads nothing does not hold the end.
pub const LAST_LINES: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests {
    use super::*;

    fn all(input: &[u8], most: usize) -> Vec<Line> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        // A small buffer, so that lines are read in pieces as they are from a pipe.
        read(std::io::BufReader::with_capacity(7, input), most, tx);
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[test]
    fn a_line_is_a_request_a_notice_or_an_answer_also_with_a_windows_line_end() {
        let said = all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"a\",\"params\":{\"x\":1}}\r\n\n{\"method\":\"b\"}\n{\"id\":\"q\",\"result\":null}\n{\"id\":4,\"error\":{\"code\":1}}",
            1000,
        );
        assert_eq!(
            said,
            vec![
                Line::Request { id: json!(1), method: "a".into(), params: json!({"x": 1}) },
                Line::Notice { method: "b".into(), params: Value::Null },
                Line::Answer { id: json!("q"), result: Ok(Value::Null) },
                Line::Answer { id: json!(4), result: Err(json!({"code": 1})) },
            ]
        );
    }

    #[test]
    fn a_line_that_is_no_message_is_told_and_the_next_is_read() {
        let said = all(b"{oops\n[1]\n{\"id\":{}, \"method\":\"a\"}\n{\"id\":3}\n\xff\xfe\n{\"method\":\"b\"}\n", 1000);
        let codes: Vec<i64> = said.iter().map(|l| if let Line::Bad { code, .. } = l { *code } else { 0 }).collect();
        assert_eq!(codes, [PARSE, INVALID_REQUEST, INVALID_REQUEST, INVALID_REQUEST, PARSE, 0]);
        assert!(matches!(&said[3], Line::Bad { id, .. } if *id == json!(3)));
    }

    #[test]
    fn a_line_past_the_bound_is_passed_over_to_its_end() {
        let long = format!("{{\"method\":\"{}\"}}\n{{\"method\":\"b\"}}\n", "x".repeat(300));
        let said = all(long.as_bytes(), 100);
        assert!(matches!(&said[0], Line::Bad { code: INVALID_REQUEST, .. }), "{said:?}");
        assert_eq!(said[1], Line::Notice { method: "b".into(), params: Value::Null });
        assert_eq!(said.len(), 2);
    }

    #[tokio::test]
    async fn a_question_dropped_is_forgotten_and_a_late_answer_is_nobodys() {
        let (out, _ended) = Out::new(std::io::sink());
        {
            let asking = out.ask("m", json!({}));
            tokio::pin!(asking);
            assert!(tokio::time::timeout(Duration::from_millis(5), &mut asking).await.is_err());
            assert_eq!(out.asked().len(), 1);
        }
        assert!(out.asked().is_empty());
        out.answered(&json!(0), Ok(json!({"late": true})));
        let (answer, ()) = tokio::join!(out.ask("m", json!({})), async {
            out.answered(&json!("1"), Ok(json!("another's")));
            out.answered(&json!(1), Ok(json!("yes")));
        });
        assert_eq!(answer, "yes");
    }
}
