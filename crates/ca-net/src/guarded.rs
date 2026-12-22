//! Requests to addresses that a server named: the authorization server of an MCP server, for one. What names them is
//! not trusted, so they are held to what `web_fetch` is ([`crate::fetch`]): no private address, however it is
//! written or resolved, no redirect to another place, an answer of a bounded size in a bounded time. A server that is
//! itself on such an address (`near`) may name others of its own network.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::fetch::{FetchError, proxy_hosts, refused_address};

/// Redirects followed at most, each to the same scheme, host and port.
const HOPS: usize = 3;

/// The kinds of address that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Public,
    /// A company's or a home's network.
    Site,
    Loopback,
    /// Link-local (the cloud metadata address is one), multicast, reserved.
    Other,
}

fn place(ip: IpAddr) -> Place {
    if refused_address(ip).is_none() {
        return Place::Public;
    }
    if ip.is_loopback() {
        return Place::Loopback;
    }
    let site = match ip {
        IpAddr::V4(a) => a.is_private() || matches!(a.octets(), [100, 64..=127, ..]),
        IpAddr::V6(a) => a.segments()[0] & 0xfe00 == 0xfc00,
    };
    if site { Place::Site } else { Place::Other }
}

/// Why an address may not be asked, from a server at `near`; `None` for one that may. A server on this machine may
/// name this machine and its network; one on a network, that network (never this machine); any, the public internet.
fn refused(ip: IpAddr, near: Option<IpAddr>) -> Option<&'static str> {
    let why = refused_address(ip)?;
    let allowed = match (near.map(place), place(ip)) {
        (Some(Place::Loopback), Place::Loopback | Place::Site) | (Some(Place::Site), Place::Site) => true,
        // A server on a link-local address itself names only that one.
        _ => near == Some(ip) && place(ip) == Place::Other,
    };
    (!allowed).then_some(why)
}

struct Kept {
    near: Option<IpAddr>,
    proxies: Vec<String>,
}

/// The addresses of a name that may be asked, or why none may.
fn kept(host: &str, found: Vec<SocketAddr>, near: Option<IpAddr>) -> Result<Vec<SocketAddr>, String> {
    let why = found.iter().find_map(|a| refused(a.ip(), near));
    let ok: Vec<SocketAddr> = found.into_iter().filter(|a| refused(a.ip(), near).is_none()).collect();
    match why {
        Some(w) if ok.is_empty() => Err(format!("{REFUSED}{host} resolves to {w}, which it may not name")),
        _ if ok.is_empty() => Err(format!("{host} resolves to no address")),
        _ => Ok(ok),
    }
}

/// How the resolver's own refusals begin, to be told from what a transport says.
const REFUSED: &str = "refused: ";

async fn resolved(host: String) -> std::io::Result<Vec<SocketAddr>> {
    tokio::task::spawn_blocking(move || (host.as_str(), 0u16).to_socket_addrs().map(Iterator::collect))
        .await
        .map_err(std::io::Error::other)?
        .map_err(|e| std::io::Error::other(format!("dns error: failed to lookup address information: {e}")))
}

impl Resolve for Kept {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_ascii_lowercase();
        let own = self.proxies.contains(&host);
        let near = self.near;
        Box::pin(async move {
            let found = resolved(host.clone()).await?;
            let ok = if own { found } else { kept(&host, found, near).map_err(std::io::Error::other)? };
            Ok(Box::new(ok.into_iter()) as Addrs)
        })
    }
}

/// What was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Where a server stands, as a request to it found out: none on the public internet. `peer` is the address the
/// request went to; through a proxy that says nothing, and the server's own name is looked at instead.
pub async fn near_of(url: &Url, peer: Option<SocketAddr>) -> Option<IpAddr> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return refused_address(ip).map(|_| ip);
    }
    if host == "localhost" || host.ends_with(".localhost") {
        return Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    if proxy_hosts().is_empty() {
        return peer.map(|p| p.ip()).filter(|ip| refused_address(*ip).is_some());
    }
    let found = resolved(host).await.unwrap_or_default();
    let all = !found.is_empty() && found.iter().all(|a| refused_address(a.ip()).is_some());
    found.first().map(SocketAddr::ip).filter(|_| all)
}

/// What a server said to a first request with no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Knocked {
    pub status: u16,
    /// Its `WWW-Authenticate` headers.
    pub challenges: Vec<String>,
    /// Where it stands, for what it may name ([`near_of`]).
    pub near: Option<IpAddr>,
}

/// Sends a server of the person's own (its address is theirs, and held to nothing) one POST as `with` makes it, and
/// follows no redirect. What it answers is not read past its headers.
pub async fn knock(
    ca: Option<&Path>,
    url: &Url,
    time: Duration,
    with: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> Result<Knocked, crate::NetError> {
    let client = crate::builder(ca)?
        .cookie_store(false)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(time)
        .build()
        .map_err(|e| crate::NetError::Other(e.to_string()))?;
    let res = with(client.post(url.clone())).send().await.map_err(|e| crate::explain(&e.with_url(plain(url))))?;
    let challenges = res.headers().get_all(reqwest::header::WWW_AUTHENTICATE);
    Ok(Knocked {
        status: res.status().as_u16(),
        challenges: challenges.iter().filter_map(|v| v.to_str().ok()).map(str::to_string).collect(),
        near: near_of(url, res.remote_addr()).await,
    })
}

/// An address by its origin alone, for an error to name.
fn plain(url: &Url) -> Url {
    url.origin().ascii_serialization().parse().unwrap_or_else(|_| url.clone())
}

/// A client for such addresses, and the guards around it.
#[derive(Clone)]
pub struct Guarded {
    client: reqwest::Client,
    near: Option<IpAddr>,
    proxied: bool,
    time: Duration,
    most: usize,
}

impl Guarded {
    /// `ca`: trusted besides the system's; `near`: where the server that names the addresses stands ([`near_of`]);
    /// `time` and `most`: what one request may take in all, and the bytes of its answer.
    pub fn new(ca: Option<&Path>, near: Option<IpAddr>, time: Duration, most: usize) -> Result<Self, crate::NetError> {
        let proxies = proxy_hosts();
        let proxied = !proxies.is_empty();
        let client = crate::builder(ca)?
            .cookie_store(false)
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(Kept { near, proxies }))
            .build()
            .map_err(|e| crate::NetError::Other(e.to_string()))?;
        Ok(Guarded { client, near, proxied, time, most })
    }

    /// The address as it may be asked: https (http only on this machine, for a server on it), no user or password,
    /// and a host that is not a forbidden address as written.
    pub fn address(&self, text: &str) -> Result<Url, FetchError> {
        let no = |why: String| Err(FetchError(why));
        let Ok(url) = Url::parse(text) else { return no("what the server names is not an address".into()) };
        if !url.username().is_empty() || url.password().is_some() {
            return no("the address has a user or a password in it".into());
        }
        let Some(host) = url.host_str() else { return no("the address has no host".into()) };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let local = host == "localhost" || host.ends_with(".localhost");
        let ip = if local {
            Some(IpAddr::V4(Ipv4Addr::LOCALHOST))
        } else {
            host.trim_matches(['[', ']']).parse::<IpAddr>().ok()
        };
        if let Some(why) = ip.and_then(|ip| refused(ip, self.near)) {
            return no(format!("{REFUSED}{host} is {why}, which it may not name"));
        }
        match url.scheme() {
            "https" => Ok(url),
            "http" if ip.is_some_and(|ip| ip.is_loopback()) => Ok(url),
            s => no(format!("{host} is named with {s}, and only https is taken")),
        }
    }

    /// The same for an address that another program is to open (the browser): what its name resolves to is looked at
    /// here, as that program will not. A name that does not resolve is left to it (a proxy may resolve it).
    pub async fn address_to_open(&self, text: &str) -> Result<Url, FetchError> {
        let url = self.address(text)?;
        if let Some(host) = url.domain() {
            let found = resolved(host.to_string()).await.unwrap_or_default();
            if let Some(why) = found.iter().find_map(|a| refused(a.ip(), self.near)) {
                return Err(FetchError(format!("{REFUSED}{host} resolves to {why}, which it may not name")));
            }
        }
        Ok(url)
    }

    /// Reads JSON (or what answers) from an address, following a redirect only within the same place.
    pub async fn get(&self, url: &str) -> Result<Answer, FetchError> {
        let first = self.address(url)?;
        self.in_time(&first, async {
            let mut cur = first.clone();
            for _ in 0..=HOPS {
                let asked = self.client.get(cur.clone()).header(reqwest::header::ACCEPT, "application/json");
                let res = self.sent(&cur, asked).await?;
                if !res.status().is_redirection() {
                    return self.read(&cur, res).await;
                }
                let to = res.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok());
                let next = to.and_then(|t| cur.join(t).ok());
                match next.filter(|n| n.origin() == cur.origin()) {
                    Some(n) => cur = self.address(n.as_str())?,
                    None => return Err(FetchError(format!("{} redirects to another place", shown(&cur)))),
                }
            }
            Err(FetchError(format!("{} redirects more than {HOPS} times", shown(&first))))
        })
        .await
    }

    /// Sends a form or JSON, as `with` puts it in the request. A redirect is an answer like any other: what was sent
    /// may be secret, and goes nowhere else.
    pub async fn post(
        &self,
        url: &str,
        with: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Answer, FetchError> {
        let url = self.address(url)?;
        let asked = with(self.client.post(url.clone()).header(reqwest::header::ACCEPT, "application/json"));
        self.in_time(&url, async {
            let res = self.sent(&url, asked).await?;
            self.read(&url, res).await
        })
        .await
    }

    async fn in_time(
        &self,
        url: &Url,
        work: impl Future<Output = Result<Answer, FetchError>>,
    ) -> Result<Answer, FetchError> {
        tokio::time::timeout(self.time, work).await.unwrap_or_else(|_| {
            Err(FetchError(format!("{} did not answer within {} s", shown(url), self.time.as_secs_f32())))
        })
    }

    async fn sent(&self, url: &Url, asked: reqwest::RequestBuilder) -> Result<reqwest::Response, FetchError> {
        let res = asked.send().await.map_err(|e| said(url, e))?;
        if !self.proxied
            && let Some(why) = res.remote_addr().and_then(|p| refused(p.ip(), self.near))
        {
            return Err(FetchError(format!("{REFUSED}the connection to {} went to {why}", shown(url))));
        }
        Ok(res)
    }

    async fn read(&self, url: &Url, mut res: reqwest::Response) -> Result<Answer, FetchError> {
        let status = res.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| said(url, e))? {
            if body.len() + chunk.len() > self.most {
                return Err(FetchError(format!("{} answered more than {} bytes", shown(url), self.most)));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Answer { status, body })
    }
}

/// An address without its query, which may hold what is not to be shown.
fn shown(url: &Url) -> String {
    format!("{}{}", url.origin().ascii_serialization(), url.path())
}

/// A transport error in words; the resolver's own, as it was.
fn said(url: &Url, e: reqwest::Error) -> FetchError {
    let mut cur = std::error::Error::source(&e);
    while let Some(s) = cur {
        let t = s.to_string();
        if t.starts_with(REFUSED) {
            return FetchError(t);
        }
        cur = s.source();
    }
    FetchError(crate::explain(&e.with_url(plain(url))).to_string())
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().expect("address")
    }

    fn guarded(near: Option<&str>) -> Guarded {
        Guarded::new(None, near.map(ip), Duration::from_secs(20), 1000).expect("client")
    }

    #[test]
    fn a_server_may_name_its_own_network_and_the_publics_only() {
        let ok = |a: &str, near: Option<&str>| refused(ip(a), near.map(ip)).is_none();
        for near in [None, Some("127.0.0.1"), Some("10.0.0.1"), Some("169.254.1.1")] {
            assert!(ok("93.184.216.34", near));
            assert!(!ok("169.254.169.254", near) && !ok("0.0.0.0", near) && !ok("224.0.0.1", near), "{near:?}");
        }
        assert!(!ok("127.0.0.1", None) && !ok("10.0.0.1", None) && !ok("fd00::1", None));
        assert!(ok("127.0.0.1", Some("::1")) && ok("192.168.1.1", Some("127.0.0.1")));
        assert!(ok("192.168.1.1", Some("10.0.0.1")) && ok("fd00::1", Some("100.64.0.1")));
        assert!(!ok("127.0.0.1", Some("10.0.0.1")), "a server on the network does not name this machine");
        let two = vec![SocketAddr::new(ip("10.0.0.1"), 0), SocketAddr::new(ip("93.184.216.34"), 0)];
        assert_eq!(kept("h.test", two.clone(), None).map(|k| k.len()), Ok(1));
        assert!(kept("h.test", two[..1].to_vec(), None).is_err_and(|e| e.contains("a private address")));
    }

    #[test]
    fn an_address_is_https_unless_it_and_the_server_are_on_this_machine() {
        let (public, here) = (guarded(None), guarded(Some("127.0.0.1")));
        assert!(public.address("https://auth.example.com/x").is_ok());
        for bad in [
            "http://auth.example.com/x",
            "https://127.0.0.1/x",
            "https://2130706433/x",
            "https://localhost/x",
            "https://[::1]/x",
            "https://10.0.0.1/",
            "https://u:p@auth.example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "nonsense",
        ] {
            assert!(public.address(bad).is_err(), "{bad}");
        }
        assert!(here.address("http://127.0.0.1:9/x").is_ok() && here.address("http://localhost:9/x").is_ok());
        assert!(here.address("http://auth.example.com/x").is_err());
        assert!(guarded(Some("10.0.0.1")).address("http://10.0.0.1/x").is_err(), "https on a network");
    }

    #[tokio::test]
    async fn a_name_that_is_this_machine_is_refused_when_it_is_connected_to_and_when_it_is_opened() {
        // `localhost.` is caught as written; the resolver is what a name of any other kind meets.
        let r = Kept { near: None, proxies: vec![] };
        assert!(r.resolve("localhost".parse().expect("name")).await.is_err());
        let r = Kept { near: Some(ip("127.0.0.1")), proxies: vec![] };
        assert!(r.resolve("localhost".parse().expect("name")).await.is_ok());
        assert!(guarded(None).address_to_open("https://localhost/x").await.is_err());
        assert!(guarded(Some("127.0.0.1")).address_to_open("http://127.0.0.1:1/x").await.is_ok());
    }

    #[tokio::test]
    async fn an_answer_too_long_too_slow_or_elsewhere_is_refused() {
        let s = MockServer::start().await;
        let other = MockServer::start().await;
        let on = |p: &str, r: ResponseTemplate| Mock::given(path(p)).respond_with(r).mount(&s);
        on("/ok", ResponseTemplate::new(200).set_body_string("{}")).await;
        on("/big", ResponseTemplate::new(200).set_body_string("x".repeat(1001))).await;
        on("/slow", ResponseTemplate::new(200).set_delay(Duration::from_secs(60))).await;
        on("/here", ResponseTemplate::new(302).insert_header("location", "/ok")).await;
        on("/loop", ResponseTemplate::new(302).insert_header("location", "/loop")).await;
        on("/away", ResponseTemplate::new(302).insert_header("location", format!("{}/ok", other.uri()))).await;
        let g = guarded(Some("127.0.0.1"));
        let get = async |p: &str| g.get(&format!("{}{p}", s.uri())).await;
        assert_eq!(get("/ok").await, Ok(Answer { status: 200, body: b"{}".to_vec() }));
        assert_eq!(get("/here").await.map(|a| a.status), Ok(200));
        assert!(get("/big").await.is_err_and(|e| e.0.contains("more than 1000 bytes")));
        assert!(get("/loop").await.is_err_and(|e| e.0.contains("more than 3 times")));
        assert!(get("/away").await.is_err_and(|e| e.0.contains("another place")));
        assert_eq!(other.received_requests().await.map(|r| r.len()), Some(0));
        let quick = Guarded { time: Duration::from_millis(200), ..g.clone() };
        assert!(quick.get(&format!("{}/slow", s.uri())).await.is_err_and(|e| e.0.contains("did not answer within")));
        // What is posted follows no redirect at all.
        let posted = g.post(&format!("{}/here", s.uri()), |r| r.body("secret")).await;
        assert_eq!(posted.map(|a| a.status), Ok(302));
        // The same server, for one on the public internet.
        assert!(guarded(None).get(&format!("{}/ok", s.uri())).await.is_err_and(|e| e.0.contains("loopback")));
    }

    #[tokio::test]
    async fn where_a_server_stands_is_told_by_its_address() {
        let at = async |u: &str, peer: Option<&str>| {
            near_of(&Url::parse(u).expect("url"), peer.map(|p| SocketAddr::new(ip(p), 1))).await
        };
        assert_eq!(at("https://10.1.1.1/mcp", None).await, Some(ip("10.1.1.1")));
        assert_eq!(at("http://localhost:3/mcp", None).await, Some(ip("127.0.0.1")));
        assert_eq!(at("https://93.184.216.34/mcp", None).await, None);
    }
}
