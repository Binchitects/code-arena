//! A guarded GET for the model's `web_fetch`: the web as a model may read it, and nothing of the machine's own
//! network. http and https only, GET only, no cookies and no credentials ever, one deadline over every hop and the
//! body, a body read as it arrives and cut at the cap, and a content type that is text before a byte of body is read.
//!
//! The address checks are three, so that no one of them is the only wall:
//! - the URL's host, when it is an address (IP literals never reach a resolver; `url` has already read the decimal,
//!   octal and hex forms of an IPv4 address into its dotted one), and the names that mean this machine;
//! - every address a name resolves to ([`Filtered`], the client's resolver, used for every hop): those that are
//!   forbidden are dropped, and a name with none left is refused;
//! - the address the connection was made to, when the response says it.
//!
//! A redirect is followed only to the same host (every hop checked again; at most five; never from https to http).
//! Another host is not followed: the page says where it goes, so that a new call asks about that host and a kept deny
//! rule on it is read. With a proxy (the system's, as every client here honours it) the proxy resolves the names: the
//! checks on the host's address when it is one still hold, and the resolver is not used for the target, so a name that
//! resolves to a private address through the proxy is the proxy's to refuse. The proxy's own name is not filtered.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// What a call reads when it names no size, and the most it may ask.
pub const DEFAULT_BYTES: usize = 1 << 20;
pub const MOST_BYTES: usize = 4 << 20;
/// How long one call may take in all: every hop and the body.
pub const TIME: Duration = Duration::from_secs(15);
/// Redirects followed at most.
pub const HOPS: usize = 5;

/// What a fetch said why it failed, in words for the model and the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct FetchError(pub String);

fn no<T>(why: impl Into<String>) -> Result<T, FetchError> {
    Err(FetchError(why.into()))
}

/// What the web answered: the last address asked, and what it said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The address that answered (after the redirects followed).
    pub url: String,
    pub status: u16,
    pub content_type: Option<String>,
    /// What was read, at most the cap.
    pub body: Vec<u8>,
    /// More was there than the cap: the rest was not read.
    pub cut: bool,
    /// The size the server said, when it did.
    pub length: Option<u64>,
    /// The address of a redirect to another host, which was not followed.
    pub moved_to: Option<String>,
    /// Redirects followed.
    pub hops: usize,
}

/// Why an address may not be fetched, or `None` for one that is the public internet's.
pub fn refused_address(ip: IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(a) => refused_v4(a),
        IpAddr::V6(a) => refused_v6(a),
    }
}

fn refused_v4(a: Ipv4Addr) -> Option<&'static str> {
    Some(match a.octets() {
        [0, ..] => "an unspecified address (0.0.0.0/8)",
        [127, ..] => "a loopback address",
        [10, ..] | [192, 168, ..] => "a private address",
        [172, b, ..] if (16..32).contains(&b) => "a private address",
        [169, 254, ..] => "a link-local address (the cloud metadata address, 169.254.169.254, is one)",
        [100, b, ..] if (64..128).contains(&b) => "a carrier-grade NAT address",
        [192, 0, 0, _] | [192, 0, 2, _] | [198, 51, 100, _] | [203, 0, 113_u8, _] => "a reserved address",
        [198, 18 | 19, ..] => "a reserved address (benchmarking)",
        [224..=239, ..] => "a multicast address",
        [240..=255, ..] => "a reserved address",
        _ => return None,
    })
}

fn refused_v6(a: Ipv6Addr) -> Option<&'static str> {
    let s = a.segments();
    // ::, ::1 and the old IPv4-compatible ::a.b.c.d.
    if s[..6] == [0; 6] {
        return Some("an unspecified, loopback or IPv4-compatible address");
    }
    // ::ffff:a.b.c.d: an IPv4 address written as IPv6, never needed for the web.
    if s[..5] == [0; 5] && s[5] == 0xffff {
        return Some("an IPv4 address written as IPv6 (IPv4-mapped)");
    }
    let embedded = |hi: u16, lo: u16| refused_v4(Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8));
    // NAT64's well-known prefix: the IPv4 address in its last 32 bits.
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
        return embedded(s[6], s[7]).map(|_| "a NAT64 address of a forbidden IPv4 address");
    }
    if s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1 {
        return Some("a local-use NAT64 address");
    }
    // 6to4: the IPv4 address in the 32 bits after 2002::/16.
    if s[0] == 0x2002 {
        return embedded(s[1], s[2]).map(|_| "a 6to4 address of a forbidden IPv4 address");
    }
    Some(match () {
        _ if s[0] & 0xfe00 == 0xfc00 => "a unique-local address",
        _ if s[0] & 0xffc0 == 0xfe80 => "a link-local address",
        _ if s[0] & 0xffc0 == 0xfec0 => "a site-local address",
        _ if s[0] & 0xff00 == 0xff00 => "a multicast address",
        _ if s[0] == 0x100 && s[1..4] == [0; 3] => "a discard-only address",
        _ if s[0] == 0x2001 && s[1] == 0 => "a Teredo address",
        _ if s[0] == 0x2001 && s[1] == 0xdb8 => "a documentation address",
        _ => return None,
    })
}

/// The resolver of the client: it keeps only the addresses a fetch may connect to. Used for every hop. A name is
/// not filtered when it is the proxy's own (the system's proxy is a place the person set, often on the company's
/// network).
struct Filtered {
    proxies: Vec<String>,
}

/// The addresses of a name that may be connected to; an error, in words, when none is.
fn keep_allowed(host: &str, found: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, String> {
    let total = found.len();
    let mut why = None;
    let kept: Vec<SocketAddr> = found
        .into_iter()
        .filter(|a| match refused_address(a.ip()) {
            Some(w) => {
                why.get_or_insert(w);
                false
            }
            None => true,
        })
        .collect();
    match (kept.is_empty(), why) {
        (true, Some(w)) => Err(format!("web_fetch refused: {host} resolves to {w}, which a fetch may not reach")),
        (true, None) if total == 0 => Err(format!("{host} resolves to no address")),
        _ => Ok(kept),
    }
}

impl Resolve for Filtered {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_ascii_lowercase();
        let own = self.proxies.contains(&host);
        Box::pin(async move {
            let asked = host.clone();
            let found = tokio::task::spawn_blocking(move || {
                (asked.as_str(), 0u16).to_socket_addrs().map(Iterator::collect::<Vec<SocketAddr>>)
            })
            .await
            .map_err(std::io::Error::other)?
            .map_err(|e| std::io::Error::other(format!("dns error: failed to lookup address information: {e}")))?;
            let kept = if own { found } else { keep_allowed(&host, found).map_err(std::io::Error::other)? };
            Ok(Box::new(kept.into_iter()) as Addrs)
        })
    }
}

/// The hosts of the system's proxies, as the environment names them.
pub(crate) fn proxy_hosts() -> Vec<String> {
    hosts_of(
        ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
            .iter()
            .filter_map(|v| std::env::var(v).ok()),
    )
}

/// Whether this program goes to the web through a proxy of the system's.
pub fn proxied() -> bool {
    !proxy_hosts().is_empty()
}

/// The hosts of proxy values (`host:port`, or an address with its scheme).
fn hosts_of(values: impl Iterator<Item = String>) -> Vec<String> {
    values
        .filter_map(|v| {
            let v = v.trim();
            let text = if v.contains("://") { v.to_string() } else { format!("http://{v}") };
            Url::parse(&text).ok()?.host_str().map(|h| h.to_ascii_lowercase())
        })
        .collect()
}

/// A client that follows no redirect (a 3xx is an answer like any other), for a caller that sends a body: with
/// `filtered` its resolver keeps only the addresses a fetch may connect to, so the connection goes to an address
/// that was checked (the name is resolved once, by that resolver, and what it returned is what is connected to).
/// A proxy still resolves the target's name itself, as for [`Fetcher`].
pub fn plain_client(filtered: bool) -> Result<reqwest::Client, crate::NetError> {
    let mut b = crate::builder(None)?.cookie_store(false).redirect(reqwest::redirect::Policy::none());
    if filtered {
        b = b.dns_resolver(Arc::new(Filtered { proxies: proxy_hosts() }));
    }
    b.build().map_err(|e| crate::NetError::Other(e.to_string()))
}

/// The same with no filter, for an address of the person's own, and with the CA they trust besides the system's.
/// `direct`: past any proxy, for an address on this machine, which a proxy does not reach.
pub fn plain_client_with(ca: Option<&Path>, direct: bool) -> Result<reqwest::Client, crate::NetError> {
    let mut b = crate::builder(ca)?.cookie_store(false).redirect(reqwest::redirect::Policy::none());
    if direct {
        b = b.no_proxy();
    }
    b.build().map_err(|e| crate::NetError::Other(e.to_string()))
}

/// A client for the model's fetches, and the guards around it.
pub struct Fetcher {
    client: reqwest::Client,
    time: Duration,
    proxied: bool,
    /// Loopback ports a test's server listens on: only a test build has this field.
    #[cfg(test)]
    allow: Vec<u16>,
}

impl Fetcher {
    /// With the company's CA trusted besides the system's, when given.
    pub fn new(ca: Option<&Path>) -> Result<Self, crate::NetError> {
        let proxies = proxy_hosts();
        let client = crate::builder(ca)?
            .cookie_store(false)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(Filtered { proxies: proxies.clone() }))
            .build()
            .map_err(|e| crate::NetError::Other(e.to_string()))?;
        Ok(Self {
            client,
            time: TIME,
            proxied: !proxies.is_empty(),
            #[cfg(test)]
            allow: vec![],
        })
    }

    /// Whether a test let this loopback address through.
    #[cfg(test)]
    fn test_lets(&self, ip: IpAddr, port: Option<u16>) -> bool {
        ip.is_loopback() && port.is_some_and(|p| self.allow.contains(&p))
    }

    /// Whether a test let this address through: never, in a program.
    #[cfg(not(test))]
    fn test_lets(&self, _ip: IpAddr, _port: Option<u16>) -> bool {
        false
    }

    /// The checks on an address before it is asked: its scheme, no user or password, and a host that is not this
    /// machine's or a forbidden address.
    fn guard(&self, url: &Url) -> Result<(), FetchError> {
        if !matches!(url.scheme(), "http" | "https") {
            return no(format!("web_fetch reads http and https addresses only, not {}:", url.scheme()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return no("web_fetch does not take an address with a user or password in it");
        }
        let Some(host) = url.host_str() else { return no("the address has no host") };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if host == "localhost" || host.ends_with(".localhost") {
            return no("web_fetch refused: localhost is this machine, which a fetch may not reach");
        }
        if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>()
            && let Some(why) = refused_address(ip)
            && !self.test_lets(ip, url.port_or_known_default())
        {
            return no(format!("web_fetch refused: {host} is {why}, which a fetch may not reach"));
        }
        Ok(())
    }

    /// One GET, with the redirects to the same host followed: what it answered, at most `max_bytes` of the body.
    pub async fn get(&self, url: &str, max_bytes: usize) -> Result<Page, FetchError> {
        let max = max_bytes.clamp(1, MOST_BYTES);
        let first = Url::parse(url.trim()).or_else(|e| no(format!("{url} is not an address ({e})")))?;
        match tokio::time::timeout(self.time, self.run(first, max)).await {
            Ok(r) => r,
            Err(_) => no(format!("{url} did not finish within {} s: nothing was kept", self.time.as_secs())),
        }
    }

    async fn run(&self, first: Url, max: usize) -> Result<Page, FetchError> {
        let mut cur = first;
        let mut hops = 0;
        loop {
            self.guard(&cur)?;
            let mut res = self
                .client
                .get(cur.clone())
                .header(
                    reqwest::header::ACCEPT,
                    "text/html,text/plain,application/json,application/xml;q=0.9,*/*;q=0.1",
                )
                .send()
                .await
                .map_err(|e| self.said(&e))?;
            if !self.proxied
                && let Some(peer) = res.remote_addr()
                && let Some(why) = refused_address(peer.ip())
                && !self.test_lets(peer.ip(), Some(peer.port()))
            {
                return no(format!("web_fetch refused: the connection went to {why}, which a fetch may not reach"));
            }
            let status = res.status();
            if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                let to = res.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok());
                let Some(to) = to else { return no(format!("{cur} redirects ({status}) with no Location")) };
                let next =
                    cur.join(to).or_else(|e| no(format!("{cur} redirects to {to}, which is no address ({e})")))?;
                if hops >= HOPS {
                    return no(format!("more than {HOPS} redirects from the address asked: stopped at {cur}"));
                }
                if cur.scheme() == "https" && next.scheme() == "http" {
                    return no(format!("{cur} redirects to {next}, from https to http: refused"));
                }
                // Another port is another service: the same host's name does not make it the same place.
                if next.host_str().map(str::to_ascii_lowercase) != cur.host_str().map(str::to_ascii_lowercase)
                    || next.port_or_known_default() != cur.port_or_known_default()
                {
                    return Ok(Page {
                        url: cur.to_string(),
                        status: status.as_u16(),
                        content_type: None,
                        body: vec![],
                        cut: false,
                        length: None,
                        moved_to: Some(next.to_string()),
                        hops,
                    });
                }
                self.guard(&next)?;
                hops += 1;
                cur = next;
                continue;
            }
            let content_type =
                res.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(String::from);
            if let Some(ct) = &content_type
                && !textual(ct)
            {
                return no(format!(
                    "{cur} answered {status} with {ct}, which is not text, JSON or XML: web_fetch reads those only, and the body was not downloaded"
                ));
            }
            let length = res.content_length();
            let mut body: Vec<u8> = Vec::new();
            let mut cut = false;
            while let Some(chunk) = res.chunk().await.map_err(|e| self.said(&e))? {
                let room = max - body.len();
                if chunk.len() > room {
                    body.extend_from_slice(&chunk[..room]);
                    cut = true;
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            if content_type.is_none() && body.iter().take(1024).any(|b| *b == 0) {
                return no(format!(
                    "{cur} answered {status} with no content type and a body that is binary: web_fetch reads text only"
                ));
            }
            return Ok(Page {
                url: cur.to_string(),
                status: status.as_u16(),
                content_type,
                body,
                cut,
                length,
                moved_to: None,
                hops,
            });
        }
    }

    /// A transport error in words; ours, from the resolver, said as it was.
    fn said(&self, e: &reqwest::Error) -> FetchError {
        let mut cur = std::error::Error::source(e);
        while let Some(s) = cur {
            let t = s.to_string();
            if t.starts_with("web_fetch refused") {
                return FetchError(t);
            }
            cur = s.source();
        }
        FetchError(crate::explain(e).to_string())
    }
}

/// Whether a content type is one web_fetch reads: text, JSON, XML.
pub fn textual(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    mime.starts_with("text/")
        || matches!(mime.as_str(), "application/json" | "application/xml" | "application/javascript")
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
}

#[cfg(test)]
mod tests;
