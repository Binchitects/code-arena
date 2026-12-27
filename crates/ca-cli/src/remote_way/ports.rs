//! A port of the host's opened here: this computer listens at 127.0.0.1 for as long as the window is there (or until it
//! is told to stop), and each connection is a channel, which the host's end joins to its own localhost. Nothing asks
//! sshd for it, so a host that forbids forwarding opens its ports all the same; and only what the person clicked is.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::channels::{Channel, Channels, Got};

/// How much is read of a connection at a time.
const READ: usize = 64 * 1024;
/// The longest the host's own port is tried.
const CONNECT: Duration = Duration::from_secs(15);

/// A connection carried over a channel until both its ways have ended, or either breaks.
async fn carry(stream: TcpStream, ch: Channel) {
    let _ = stream.set_nodelay(true);
    let (mut from, mut to) = stream.into_split();
    let Channel { mut tx, mut rx } = ch;
    let up = async move {
        let mut buf = vec![0u8; READ];
        loop {
            match from.read(&mut buf).await {
                Ok(0) => return tx.end(),
                Ok(n) => {
                    if tx.send(Bytes::copy_from_slice(&buf[..n])).await.is_err() {
                        return;
                    }
                }
                // Its channel is given up as `tx` goes.
                Err(_) => return,
            }
        }
    };
    let down = async move {
        loop {
            match rx.next().await {
                Got::Data(d) => {
                    if to.write_all(&d).await.is_err() {
                        return;
                    }
                }
                Got::End => drop(to.shutdown().await),
                Got::Head(_) => {}
                // Given up, cut, or both have ended.
                Got::Error(_) | Got::Cut => return,
            }
        }
    };
    let mut up = std::pin::pin!(up);
    let mut down = std::pin::pin!(down);
    let mut sends = true;
    loop {
        tokio::select! {
            () = &mut up, if sends => sends = false,
            () = &mut down => return,
        }
    }
}

/// The host's end: a connection of its own to `port` of its localhost.
pub async fn serve(port: &Value, ch: Channel) {
    let Some(port) = port.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0) else {
        return ch.tx.error("no port");
    };
    let connect = async {
        match TcpStream::connect(("127.0.0.1", port)).await {
            Ok(s) => Ok(s),
            Err(_) => TcpStream::connect(("::1", port)).await,
        }
    };
    match tokio::time::timeout(CONNECT, connect).await {
        Ok(Ok(s)) => carry(s, ch).await,
        _ => ch.tx.error("refused"),
    }
}

/// The host's ports open here, for one window.
pub struct Forwards {
    channels: Arc<Channels>,
    open: Mutex<BTreeMap<u16, Forward>>,
}

struct Forward {
    local: u16,
    /// Listens, and carries what came: all of it goes with it.
    task: tokio::task::AbortHandle,
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Forwards {
    pub fn new(channels: Arc<Channels>) -> Forwards {
        Forwards { channels, open: Mutex::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<u16, Forward>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This computer's port for `port` of the host's: the one open already, else a new one, of the same number where
    /// that is free here. It listens at 127.0.0.1 alone.
    pub fn open(&self, port: u16) -> Result<u16, String> {
        let mut open = self.lock();
        if let Some(f) = open.get(&port) {
            return Ok(f.local);
        }
        let here = |p: u16| std::net::TcpListener::bind(("127.0.0.1", p));
        let listener = here(port).or_else(|_| here(0)).and_then(|l| {
            l.set_nonblocking(true)?;
            TcpListener::from_std(l)
        });
        let listener = listener.map_err(|e| format!("this computer has no port for it: {e}"))?;
        let local = listener.local_addr().map_err(|e| e.to_string())?.port();
        let channels = self.channels.clone();
        let task = tokio::spawn(async move {
            let mut carried = tokio::task::JoinSet::new();
            loop {
                let stream = tokio::select! {
                    s = listener.accept() => match s {
                        Ok((s, _)) => s,
                        // Too many files open, say: it goes on once some are closed.
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    },
                    Some(_) = carried.join_next() => continue,
                };
                // Without a line, or with too much open already, the connection is closed as a port nobody is at closes it.
                if let Ok(ch) = channels.open(&json!({"port": port})) {
                    carried.spawn(carry(stream, ch));
                }
            }
        });
        open.insert(port, Forward { local, task: task.abort_handle() });
        Ok(local)
    }

    pub fn stop(&self, port: u16) {
        self.lock().remove(&port);
    }

    pub fn stop_all(&self) {
        self.lock().clear();
    }

    /// `[{port, local}]`, by the host's number.
    pub fn items(&self) -> Value {
        self.lock().iter().map(|(p, f)| json!({"port": p, "local": f.local})).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_way::channels::tests::joined;
    use crate::remote_way::channels::{End, Heard};

    /// A window's channels whose host opens what it is asked for on this machine.
    fn host() -> Arc<Channels> {
        let (w, h) = (Channels::new(End::Window), Channels::new(End::Host));
        let (_, mut at_host) = joined(w.clone(), h);
        tokio::spawn(async move {
            while let Some(Heard::Opened(what, ch)) = at_host.recv().await {
                tokio::spawn(async move { serve(&what["port"], ch).await });
            }
        });
        w
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_port_of_the_host_s_is_open_here_and_each_way_ends_by_itself() {
        let server = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = server.local_addr().expect("addr").port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = server.accept().await {
                tokio::spawn(async move {
                    // It answers once the question has ended.
                    let mut asked = Vec::new();
                    c.read_to_end(&mut asked).await.expect("read");
                    asked.reverse();
                    c.write_all(&asked).await.expect("write");
                });
            }
        });
        let f = Forwards::new(host());
        let local = f.open(port).expect("open");
        // The host is this machine: its number is taken here.
        assert_ne!(local, port);
        assert_eq!(f.open(port), Ok(local), "opened once");
        assert_eq!(f.items(), json!([{"port": port, "local": local}]));
        let asked: Vec<u8> = (0..300_000u32).map(|n| (n % 253) as u8).collect();
        let mut c = TcpStream::connect(("127.0.0.1", local)).await.expect("connects");
        c.write_all(&asked).await.expect("write");
        c.shutdown().await.expect("shut");
        let mut got = Vec::new();
        c.read_to_end(&mut got).await.expect("read");
        got.reverse();
        assert!(got == asked, "{} bytes", got.len());
        // Stopped: nobody listens, and what was open is closed.
        let mut c = TcpStream::connect(("127.0.0.1", local)).await.expect("connects");
        f.stop(port);
        let mut end = [0u8; 1];
        let ended = tokio::time::timeout(Duration::from_secs(20), c.read(&mut end)).await.expect("closed");
        assert!(matches!(ended, Ok(0) | Err(_)), "{ended:?}");
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while TcpStream::connect(("127.0.0.1", local)).await.is_ok() {
            assert!(std::time::Instant::now() < end, "it listens still");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(f.items(), json!([]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_port_nobody_is_at_and_a_line_that_is_gone_close_the_connection() {
        let held = tokio::net::TcpSocket::new_v4().expect("socket");
        held.bind("127.0.0.1:0".parse().expect("addr")).expect("bind");
        let nobody = held.local_addr().expect("addr").port();
        let w = host();
        let f = Forwards::new(w.clone());
        let local = f.open(nobody).expect("open");
        for cut in [false, true] {
            if cut {
                w.ended(None);
            }
            let mut c = TcpStream::connect(("127.0.0.1", local)).await.expect("connects");
            let mut end = [0u8; 1];
            let ended = tokio::time::timeout(Duration::from_secs(20), c.read(&mut end)).await.expect("closed");
            assert!(matches!(ended, Ok(0) | Err(_)), "{ended:?}");
        }
    }
}
