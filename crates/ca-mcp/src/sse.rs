//! Server-sent events, read as they come: each event's data, and what the stream says of itself (the last event's
//! id, how long to wait before connecting again) for a stream the server closes early and resumes.

/// One stream's events, from its bytes.
#[derive(Default)]
pub(crate) struct Events {
    buf: String,
    /// The id of the last event that had one: the `Last-Event-ID` a resumed stream starts after.
    pub last_id: Option<String>,
    /// How long the server asked to be waited for before connecting again (`retry:`), in ms.
    pub retry: Option<u64>,
}

impl Events {
    /// Takes in bytes and gives each event's data that is now complete (events with no data give none).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.push_str(&String::from_utf8_lossy(chunk));
        // Lines may end with CRLF; an event ends at a blank line.
        if self.buf.contains('\r') {
            self.buf = self.buf.replace("\r\n", "\n");
        }
        let mut out = Vec::new();
        while let Some(end) = self.buf.find("\n\n") {
            let event: String = self.buf.drain(..end + 2).collect();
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
            if !data.trim().is_empty() {
                out.push(data);
            }
        }
        out
    }

    /// What is left that no blank line ended (a server that closed without one).
    pub fn rest(&mut self) -> String {
        std::mem::take(&mut self.buf)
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
}
