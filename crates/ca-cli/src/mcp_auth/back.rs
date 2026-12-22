//! Where the browser comes back to: a page on 127.0.0.1, on a free port, for as long as one sign-in lasts. It takes
//! one address, from this machine's browser, and says how the sign-in ended.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};

const PATH: &str = "/callback";
/// What a request's head may take, in bytes and in time.
const MOST: usize = 16 << 10;
const TIME: Duration = Duration::from_secs(10);

/// The browser, back with the words of an address; it waits for the page that says how it went.
pub struct Back {
    pub query: String,
    stream: TcpStream,
}

/// How a sign-in ended, for the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Done,
    Failed,
    /// Not the sign-in that is waited for.
    Stranger,
}

impl Back {
    pub async fn say(self, how: Ended) {
        let (status, title, text) = match how {
            Ended::Done => ("200 OK", "Signed in", "You can close this page and go back to Code Arena."),
            Ended::Failed => ("400 Bad Request", "Not signed in", "Code Arena says why. You can close this page."),
            Ended::Stranger => {
                ("400 Bad Request", "Not signed in", "This is not the sign-in that Code Arena is waiting for.")
            }
        };
        answer(self.stream, status, title, text).await;
    }
}

pub struct Listener {
    pub port: u16,
    pub came: mpsc::Receiver<Back>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Listener {
    pub async fn open() -> std::io::Result<Listener> {
        let l = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = l.local_addr()?.port();
        let (tx, came) = mpsc::channel(4);
        let task = tokio::spawn(async move {
            // A browser opens connections it says nothing on: each is waited for beside the others.
            let room = Arc::new(Semaphore::new(16));
            loop {
                let Ok(slot) = room.clone().acquire_owned().await else { return };
                let Ok((stream, _)) = l.accept().await else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _slot = slot;
                    if let Ok(Some(b)) = tokio::time::timeout(TIME, take(stream, port)).await {
                        let _ = tx.send(b).await;
                    }
                });
            }
        });
        Ok(Listener { port, came, task })
    }

    pub fn redirect(&self) -> String {
        format!("http://127.0.0.1:{}{PATH}", self.port)
    }
}

/// Reads a request; one that is not the browser coming back is answered here.
async fn take(mut stream: TcpStream, port: u16) -> Option<Back> {
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await.ok().filter(|n| *n > 0)?;
        head.extend_from_slice(&buf[..n]);
        if head.len() > MOST {
            return None;
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?, first.next()?);
    // A page elsewhere whose name was made to resolve here says its own name.
    let host =
        lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("host")).map(|(_, v)| v.trim()));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" || path != PATH || host != Some(format!("127.0.0.1:{port}").as_str()) {
        answer(stream, "404 Not Found", "Nothing here", "This page is only for a sign-in to come back to.").await;
        return None;
    }
    Some(Back { query: query.to_string(), stream })
}

async fn answer(mut stream: TcpStream, status: &str, title: &str, text: &str) {
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{title}</title>\
         <body style=\"font:16px system-ui;margin:4em auto;max-width:32em\"><h1>{title}</h1><p>{text}</p></body></html>"
    );
    // The address holds the code: it is kept nowhere and told to nobody.
    let whole = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
         Connection: close\r\n\r\n{page}",
        page.len()
    );
    let _ = tokio::time::timeout(TIME, async {
        let _ = stream.write_all(whole.as_bytes()).await;
        let _ = stream.shutdown().await;
    })
    .await;
}
