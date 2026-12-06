//! Server-sent events, read as they come: each event's data, and what the stream says of itself (the last event's
//! id, how long to wait before connecting again) for a stream the server closes early and resumes.

/// One stream's events, from its bytes.
#[derive(Default)]
pub(crate) struct Events {
    /// Bytes no blank line has ended yet: read as text only once their event is whole, so a character cut between
    /// two chunks comes out whole.
    buf: Vec<u8>,
    /// How far `buf` was searched for an event's end.
    searched: usize,
    /// The id of the last event that had one: the `Last-Event-ID` a resumed stream starts after.
    pub last_id: Option<String>,
    /// How long the server asked to be waited for before connecting again (`retry:`), in ms.
    pub retry: Option<u64>,
}

impl Events {
    /// Takes in bytes and gives each event's data that is now complete (events with no data give none).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        // Lines may end with CRLF: each is made LF, a CR that ends one chunk with the LF that begins the next.
        let from = self.buf.len().saturating_sub(1);
        self.buf.extend_from_slice(chunk);
        if chunk.contains(&b'\r') || self.buf.get(from) == Some(&b'\r') {
            let mut w = from;
            for r in from..self.buf.len() {
                if self.buf[r] == b'\r' && self.buf.get(r + 1) == Some(&b'\n') {
                    continue;
                }
                self.buf[w] = self.buf[r];
                w += 1;
            }
            self.buf.truncate(w);
        }
        let mut out = Vec::new();
        // An event ends at a blank line: looked for from just before what was searched already (its last LF may
        // be the first of the two, and a CR dropped there moved the next byte back).
        let mut start = self.searched.saturating_sub(2);
        while let Some(end) = self.buf.get(start..).and_then(|b| b.windows(2).position(|w| w == b"\n\n")) {
            let event: Vec<u8> = self.buf.drain(..start + end + 2).collect();
            start = 0;
            if let Some(data) = self.take(&String::from_utf8_lossy(&event)) {
                out.push(data);
            }
        }
        self.searched = self.buf.len();
        out
    }

    /// One whole event's fields taken in; its data, when it has any.
    fn take(&mut self, event: &str) -> Option<String> {
        let mut data = Vec::new();
        for line in event.lines() {
            let (field, value) = match line.split_once(':') {
                Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                None => (line, ""),
            };
            match field {
                "data" => data.push(value),
                "id" => self.last_id = Some(value.to_string()),
                "retry" => {
                    if let Ok(ms) = value.trim().parse() {
                        self.retry = Some(ms);
                    }
                }
                _ => {}
            }
        }
        // An event with no data, or only empty data (a stream's priming event), gives nothing.
        let data = data.join("\n");
        (!data.trim().is_empty()).then_some(data)
    }

    /// What is left that no blank line ended (a server that closed without one).
    pub fn rest(&mut self) -> String {
        self.searched = 0;
        String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned()
    }

    /// What a stream that ended in the middle of an event left: each whole `data:` line of it, on its own. The event
    /// is let go (its id is not taken), so the next stream starts clean.
    pub fn cut(&mut self) -> Vec<String> {
        self.rest().lines().filter_map(|l| l.strip_prefix("data:")).map(|d| d.trim().to_string()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_their_ids_and_the_wait_asked() {
        let mut e = Events::default();
        assert!(e.push(b"id: 7\ndata:\n\n").is_empty());
        assert_eq!(e.last_id.as_deref(), Some("7"));
        assert_eq!(e.push(b"retry: 250\r\ndata: {\"a\":\r\ndata: 1}\r\n"), Vec::<String>::new());
        assert_eq!(e.push(b"\r\n"), vec!["{\"a\":\n1}".to_string()]);
        assert_eq!(e.retry, Some(250));
        assert_eq!(e.push(b": a comment\n\ndata: x\n\ndata: y"), vec!["x".to_string()]);
        assert_eq!(e.rest(), "data: y");
    }

    #[test]
    fn a_character_cut_between_chunks_comes_out_whole() {
        let text = "سلام 🙂";
        let event = format!("data: {text}\r\n\r\n").into_bytes();
        // Cut inside the Persian letter (two bytes), inside the emoji (four) and between the CR and the LF.
        let persian = event.iter().position(|&b| b >= 0x80).expect("a multi-byte letter") + 1;
        let emoji = event.iter().position(|&b| b == 0xF0).expect("the emoji") + 2;
        let crlf = event.len() - 1;
        let mut e = Events::default();
        let mut got = Vec::new();
        let mut from = 0;
        for at in [persian, emoji, crlf, event.len()] {
            got.extend(e.push(&event[from..at]));
            from = at;
        }
        assert_eq!(got, vec![text.to_string()]);
        // What a stream cut short left ends with whole characters too.
        assert!(e.push(&"data: ب".as_bytes()[..7]).is_empty());
        assert!(e.push(&"ب".as_bytes()[1..]).is_empty());
        assert_eq!(e.rest(), "data: ب");
    }
}
