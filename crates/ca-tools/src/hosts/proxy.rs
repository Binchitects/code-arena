//! The proxy itself: one request a connection, `CONNECT` or plain HTTP, let through or refused by the host it names.
//!
//! The name decides first, so one that is not listed is never looked up (a lookup carries words out by itself). A
//! listed one is resolved here, once, and the connection goes to an address that was looked at: a redirect is a new
//! request, and a changed answer of the resolver's is looked at anew each time. An address that is not the public
//! internet's, or is this machine's own, is refused unless the list has it.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, oneshot};

use super::{Refused, SETTING, State, Why};

/// A request's head at most.
const HEAD: usize = 64 * 1024;
/// How long the head may take to come, a name to resolve, and each of its addresses to answer.
const HEAD_TIME: Duration = Duration::from_secs(30);
const LOOK_TIME: Duration = Duration::from_secs(20);
const CONNECT_TIME: Duration = Duration::from_secs(10);
/// Connections at once: each holds two of this program's descriptors, which it needs for its own work too. One more
/// waits for its turn.
const MOST: usize = 128;

type Found = Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>> + Send>>;
/// What resolves a name.
pub(super) type Look = dyn Fn(String, u16) -> Found + Send + Sync;

/// The system's resolver; `localhost` and the names under it are this machine without asking it.
pub(super) fn system() -> Arc<Look> {
    Arc::new(|host, port| {
        Box::pin(async move {
            if host == "localhost" || host.ends_with(".localhost") {
                let here = [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)];
                return Ok(here.map(|ip| SocketAddr::new(ip, port)).to_vec());
            }
            Ok(tokio::net::lookup_host((host, port)).await?.collect())
        })
    })
}

/// Where commands knock.
pub(super) enum Door {
    #[cfg(target_os = "linux")]
    Socket(std::os::unix::net::UnixListener),
    Port(std::net::TcpListener),
}

/// Starts the proxy on a thread of its own, which ends when `stopped` does: a session is made where no runtime need be,
/// and what its commands fetch never waits for its other work.
pub(super) fn start(door: Door, state: Arc<State>, look: Arc<Look>, stopped: oneshot::Receiver<()>) -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build()?;
    let door = {
        let _in = rt.enter();
        match door {
            #[cfg(target_os = "linux")]
            Door::Socket(l) => {
                l.set_nonblocking(true)?;
                Open::Socket(tokio::net::UnixListener::from_std(l)?)
            }
            Door::Port(l) => {
                l.set_nonblocking(true)?;
                Open::Port(tokio::net::TcpListener::from_std(l)?)
            }
        }
    };
    std::thread::Builder::new().name("hosts-proxy".into()).spawn(move || {
        rt.block_on(async {
            tokio::select! {
                () = accept(door, state, look) => {}
                _ = stopped => {}
            }
        });
        // A name that is still being looked up is not waited for.
        rt.shutdown_background();
    })?;
    Ok(())
}

enum Open {
    #[cfg(target_os = "linux")]
    Socket(tokio::net::UnixListener),
    Port(tokio::net::TcpListener),
}

async fn accept(door: Open, state: Arc<State>, look: Arc<Look>) {
    let room = Arc::new(Semaphore::new(MOST));
    loop {
        let Ok(turn) = room.clone().acquire_owned().await else { return };
        let (state, look) = (state.clone(), look.clone());
        let failed = match &door {
            #[cfg(target_os = "linux")]
            Open::Socket(l) => match l.accept().await {
                Ok((s, _)) => {
                    tokio::spawn(async move {
                        serve(s, &state, look.as_ref()).await;
                        drop(turn);
                    });
                    false
                }
                Err(_) => true,
            },
            Open::Port(l) => match l.accept().await {
                Ok((s, _)) => {
                    tokio::spawn(async move {
                        serve(s, &state, look.as_ref()).await;
                        drop(turn);
                    });
                    false
                }
                Err(_) => true,
            },
        };
        if failed {
            // No descriptor is left for now: tried again, not in a tight loop.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// What a request asks for.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    host: String,
    port: u16,
    /// The head to send on to the host; `None` for `CONNECT`, whose bytes go on as they come.
    head: Option<Vec<u8>>,
}

/// A request that is not carried out: its status and what is said of it.
struct No(u16, String);

fn bad(why: &str) -> No {
    No(400, why.to_string())
}

pub(super) async fn serve<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, state: &State, look: &Look) {
    let (head, rest) = match tokio::time::timeout(HEAD_TIME, read_head(&mut s)).await {
        Ok(Ok(Some(read))) => read,
        Ok(Ok(None)) => return,
        Ok(Err(no)) => return refuse(&mut s, no).await,
        Err(_) => return,
    };
    let asked = match asked(&head) {
        Ok(a) => a,
        Err(no) => return refuse(&mut s, no).await,
    };
    let mut there = match reach(&asked, state, look).await {
        Ok(t) => t,
        Err(no) => return refuse(&mut s, no).await,
    };
    let begun = async {
        match &asked.head {
            Some(head) => there.write_all(head).await?,
            None => s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?,
        }
        there.write_all(&rest).await
    };
    if begun.await.is_ok() {
        // Until both sides are done; a command that ends closes its own.
        let _ = tokio::io::copy_bidirectional(&mut s, &mut there).await;
    }
}

/// A request's head, to its empty line, and what came after it; `None` when the other side closed without one.
async fn read_head<S: AsyncRead + Unpin>(s: &mut S) -> Result<Option<(Vec<u8>, Vec<u8>)>, No> {
    let mut all = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf).await {
            Ok(0) | Err(_) => return Ok(None),
            Ok(n) => {
                let from = all.len().saturating_sub(3);
                all.extend_from_slice(&buf[..n]);
                if let Some(end) = all[from..].windows(4).position(|w| w == b"\r\n\r\n") {
                    let rest = all.split_off(from + end + 4);
                    return Ok(Some((all, rest)));
                }
                if all.len() > HEAD {
                    return Err(No(431, "the request's head is too long".into()));
                }
            }
        }
    }
}

/// Reads a request's head. What could be read in two ways is refused: the host that is looked at must be the one the
/// request goes to.
fn asked(head: &[u8]) -> Result<Asked, No> {
    let text = std::str::from_utf8(head).map_err(|_| bad("the request's head is not text"))?;
    let text = text.strip_suffix("\r\n\r\n").unwrap_or(text);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or_default();
    if text.split("\r\n").any(|l| l.bytes().any(|b| b < b' ' && b != b'\t')) {
        return Err(bad("the request's head has a control character in it"));
    }
    let parts: Vec<&str> = first.split(' ').collect();
    let [method, target, version] = parts[..] else { return Err(bad("the request's first line does not read")) };
    if !version.starts_with("HTTP/1.") || method.is_empty() || !method.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("the request's first line does not read"));
    }
    if method == "CONNECT" {
        let (host, port) = authority(target, None)?;
        return Ok(Asked { host, port, head: None });
    }
    let whole = target.split_once("://").filter(|(scheme, _)| scheme.eq_ignore_ascii_case("http"));
    let Some((_, after)) = whole else {
        return Err(bad("this is a proxy: it takes CONNECT, and requests with a whole http:// address"));
    };
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let (host, port) = authority(&after[..end], Some(80))?;
    let path = after[end..].split('#').next().unwrap_or_default();
    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut out = format!("{method} {slash}{path} HTTP/1.1\r\nHost: {}\r\n", &after[..end]);
    let mut headers = Vec::new();
    for l in lines {
        let Some((name, value)) = l.split_once(':') else { return Err(bad("a header does not read")) };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(bad("a header does not read"));
        }
        headers.push((name, value.trim()));
    }
    // What holds for one connection alone, by its own word or by `Connection`'s, ends here; and the host is the one
    // asked for, whatever a `Host` of the request's says.
    let mut own: Vec<String> =
        ["host", "connection", "keep-alive", "upgrade", "te"].iter().map(|s| s.to_string()).collect();
    for (_, v) in headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("connection")) {
        let named = v.split(',').map(|t| t.trim().to_ascii_lowercase());
        // How long the body is stays said, whatever the header would have dropped.
        own.extend(named.filter(|n| n != "content-length" && n != "transfer-encoding"));
    }
    for (name, value) in headers {
        let n = name.to_ascii_lowercase();
        if !n.starts_with("proxy-") && !own.contains(&n) {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    // One request a connection: the next is decided for itself.
    out.push_str("Connection: close\r\n\r\n");
    Ok(Asked { host, port, head: Some(out.into_bytes()) })
}

/// The host and port of `host:port`, the host as it is compared.
fn authority(text: &str, port: Option<u16>) -> Result<(String, u16), No> {
    let no = || bad("the address asked for has no host and port that read");
    let (host, given) = match text.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, Some(p)),
        _ => (text, None),
    };
    let port = match given {
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse().map_err(|_| no())?,
        Some(_) => return Err(no()),
        None => port.ok_or_else(no)?,
    };
    if host.starts_with('[') {
        return ca_core::hosts::address(host).map(|ip| (ip.to_string(), port)).ok_or_else(no);
    }
    if let Some(ip) = ca_core::hosts::address(host).filter(|_| !host.contains(':')) {
        return Ok((ip.to_string(), port));
    }
    ca_core::hosts::name(host).map(|h| (h, port)).ok_or_else(no)
}

/// A connection to the host asked for, when the list lets it through.
async fn reach(asked: &Asked, state: &State, look: &Look) -> Result<TcpStream, No> {
    let (host, port) = (asked.host.as_str(), asked.port);
    let mut addresses = match host.parse::<IpAddr>() {
        Ok(ip) if state.has(ip, port) => vec![SocketAddr::new(ip, port)],
        Err(_) if state.names(host, port) => {
            match tokio::time::timeout(LOOK_TIME, look(host.to_string(), port)).await {
                Ok(Ok(found)) => found,
                Ok(Err(e)) => return Err(No(502, format!("{host} could not be looked up: {e}"))),
                Err(_) => return Err(No(504, format!("{host} was not found in {} s", LOOK_TIME.as_secs()))),
            }
        }
        _ => return Err(said(&state.refuse(host, port, Why::NotListed))),
    };
    let here = host == "localhost" || host.ends_with(".localhost");
    let mut why = None;
    addresses.retain_mut(|a| {
        let ip = a.ip().to_canonical();
        // The port asked for, whatever the resolver gives with an address.
        *a = SocketAddr::new(ip, port);
        match ca_net::fetch::refused_address(ip) {
            // `localhost` was listed by that name, which can lead nowhere else.
            Some(w) if !(state.has(ip, port) || here && ip.is_loopback()) => {
                why.get_or_insert_with(|| {
                    format!("{}, {w}", if matches!(port, 80 | 443) { ip.to_string() } else { a.to_string() })
                });
                false
            }
            _ => true,
        }
    });
    if let (true, Some(w)) = (addresses.is_empty(), why) {
        return Err(said(&state.refuse(host, port, Why::Private(w))));
    }
    let mut last = format!("{host} has no address");
    for a in addresses {
        match tokio::time::timeout(CONNECT_TIME, TcpStream::connect(a)).await {
            Ok(Ok(there)) => {
                // This machine under a public address of its own: its services listen there too.
                let own = there.local_addr().is_ok_and(|l| l.ip().to_canonical() == a.ip());
                if own && !a.ip().is_loopback() && !state.has(a.ip(), port) {
                    let what = format!("{}, an address of this computer's own", a.ip());
                    return Err(said(&state.refuse(host, port, Why::Private(what))));
                }
                let _ = there.set_nodelay(true);
                return Ok(there);
            }
            Ok(Err(e)) => last = format!("{host} could not be reached: {e}"),
            Err(_) => last = format!("{host} did not answer in {} s", CONNECT_TIME.as_secs()),
        }
    }
    if ca_net::fetch::proxied() {
        last.push_str(" (connections of commands go out directly, not through this computer's own proxy)");
    }
    Err(No(502, last))
}

/// A refusal in words, for the programs that show a proxy's answer.
fn said(r: &Refused) -> No {
    No(
        403,
        match &r.why {
            Why::NotListed => {
                format!("{} is not among the hosts commands may reach: the person can add it to {SETTING}", r.host)
            }
            Why::Private(what) => format!(
                "{} leads to {what}, which commands may not reach: the person can add that address to {SETTING}",
                r.host
            ),
        },
    )
}

async fn refuse<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S, No(status, why): No) {
    let words = match status {
        403 => "Forbidden",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        504 => "Gateway Timeout",
        _ => "Bad Request",
    };
    let body = format!("Code Arena: {why}.\n");
    let head = format!(
        "HTTP/1.1 {status} {words}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if s.write_all((head + &body).as_bytes()).await.is_err() || s.shutdown().await.is_err() {
        return;
    }
    // A body still on its way is read for a moment: closed on it, the other side might lose the answer.
    let mut buf = [0u8; 8192];
    let _ =
        tokio::time::timeout(Duration::from_secs(1), async { while s.read(&mut buf).await.is_ok_and(|n| n > 0) {} })
            .await;
}

#[cfg(test)]
mod tests;
