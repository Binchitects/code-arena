//! The hosts the agent's commands may reach (`tools.sandboxHosts`), as they are written: a name (`example.com`), every
//! name under one (`*.example.com`), an address (`10.1.2.3`) or a network (`10.1.0.0/16`), each with a port or without
//! (`example.com:8443`). Without one it stands for the ports of http and https, 80 and 443. What an entry means and what
//! a project may narrow it to are decided here alone; who asks and what is connected to is the proxy's (`ca_tools::hosts`).

use std::fmt;
use std::net::IpAddr;

/// The entry that lets no host through: a list with nothing else in it shuts the network, where an empty list is no
/// list at all.
pub const NONE: &str = "none";

/// The ports an entry with no port stands for.
const WEB: [u16; 2] = [80, 443];

#[derive(Debug, Clone, PartialEq, Eq)]
enum What {
    Name(String),
    /// Every name that ends in this one (`.example.com`), the name itself not among them.
    Under(String),
    Net(IpAddr, u8),
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    what: What,
    port: Option<u16>,
}

/// A name as it is compared: lower case, without the dot that may end it. `None` where it is no host's name.
pub fn name(text: &str) -> Option<String> {
    let t = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
    let label = |l: &str| {
        !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    (t.len() <= 253 && t.split('.').all(label)).then_some(t)
}

/// An address as it is compared: an IPv4 one written as IPv6 (`::ffff:10.0.0.1`) is the IPv4 one.
pub fn address(text: &str) -> Option<IpAddr> {
    let bare = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(text);
    bare.parse::<IpAddr>().ok().map(|a| a.to_canonical())
}

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(a) => (u128::from(u32::from(a)) << 96, 32),
        IpAddr::V6(a) => (u128::from(a), 128),
    }
}

/// Whether `ip` is in the network of the first `len` bits of `net`.
fn within(net: IpAddr, len: u8, ip: IpAddr) -> bool {
    let ((n, whole), (i, other)) = (bits(net), bits(ip));
    whole == other && (len == 0 || (n ^ i) >> (128 - u32::from(len)) == 0)
}

impl Host {
    /// An entry, or why it is none.
    pub fn parse(text: &str) -> Result<Host, String> {
        let t = text.trim();
        let no = |why: &str| Err(format!("\"{t}\" is not a host: {why}"));
        if t.contains("://") || t.contains('@') {
            return no("write its name alone, without https:// or a user");
        }
        // A network, or an address in brackets, or one with more than one colon (IPv6), before a name's port is looked for.
        let (host, port) = match t.rsplit_once(':') {
            Some((h, p)) if h.ends_with(']') || !h.contains(':') => match p.parse::<u16>() {
                Ok(p) if p > 0 => (h, Some(p)),
                _ => return no("its port is not a number from 1 to 65535"),
            },
            _ => (t, None),
        };
        let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        if let Some((net, len)) = host.split_once('/') {
            let Some(ip) = address(net) else { return no("write its name alone, without a path") };
            return match len.parse::<u8>() {
                Ok(l) if l > 0 && l <= bits(ip).1 => Ok(Host { what: What::Net(ip, l), port }),
                _ => no("a network's size is a number of bits, like 10.1.0.0/16"),
            };
        }
        if let Some(ip) = address(host) {
            return Ok(Host { what: What::Net(ip, bits(ip).1), port });
        }
        if let Some(under) = host.strip_prefix("*.") {
            return match name(under) {
                Some(n) if n.contains('.') || n == "localhost" => Ok(Host { what: What::Under(format!(".{n}")), port }),
                Some(_) => no("a star stands before a name of two parts at least, like *.example.com"),
                None => no("a star stands only before the first dot, like *.example.com"),
            };
        }
        if host.contains('*') {
            return no("a star stands only before the first dot, like *.example.com");
        }
        match name(host) {
            Some(n) => Ok(Host { what: What::Name(n), port }),
            None if !host.is_ascii() => no("write a name with other letters in its xn-- form"),
            None => no("a name has letters, digits, dots and hyphens only"),
        }
    }

    fn port(&self, port: u16) -> bool {
        self.port.map_or(WEB.contains(&port), |p| p == port)
    }

    /// Whether the entry names this host (a name as [`name`] gives it) at this port.
    fn names(&self, host: &str, port: u16) -> bool {
        self.port(port)
            && match &self.what {
                What::Name(n) => n == host,
                What::Under(end) => host.len() > end.len() && host.ends_with(end.as_str()),
                What::Net(..) => false,
            }
    }

    /// Whether the entry is an address or a network that has this address, at this port.
    fn has(&self, ip: IpAddr, port: u16) -> bool {
        self.port(port) && matches!(self.what, What::Net(net, len) if within(net, len, ip.to_canonical()))
    }

    /// Whether all this entry lets through is let through by `wider` too.
    fn inside(&self, wider: &Host) -> bool {
        let port = match (self.port, wider.port) {
            (a, b) if a == b => true,
            (Some(p), None) => WEB.contains(&p),
            _ => false,
        };
        port && match (&self.what, &wider.what) {
            (What::Name(a), What::Name(b)) => a == b,
            (What::Name(a), What::Under(end)) => a.len() > end.len() && a.ends_with(end.as_str()),
            (What::Under(a), What::Under(end)) => a.ends_with(end.as_str()),
            (What::Net(a, l), What::Net(b, m)) => l >= m && within(*b, *m, *a),
            _ => false,
        }
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.what {
            What::Name(n) => write!(f, "{n}")?,
            What::Under(end) => write!(f, "*{end}")?,
            What::Net(ip, len) if *len == bits(*ip).1 => match (ip, self.port) {
                (IpAddr::V6(a), Some(_)) => write!(f, "[{a}]")?,
                _ => write!(f, "{ip}")?,
            },
            What::Net(ip @ IpAddr::V6(_), len) if self.port.is_some() => write!(f, "[{ip}/{len}]")?,
            What::Net(ip, len) => write!(f, "{ip}/{len}")?,
        }
        match self.port {
            Some(p) => write!(f, ":{p}"),
            None => Ok(()),
        }
    }
}

/// The list in force.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hosts(Vec<Host>);

impl Hosts {
    /// The entries that read, and why each of the others does not. One that does not read lets nothing through: a list
    /// of such entries alone shuts the network, it does not open it.
    pub fn parse<S: AsRef<str>>(list: &[S]) -> (Hosts, Vec<String>) {
        let (mut hosts, mut wrong) = (Vec::new(), Vec::new());
        for t in list.iter().map(AsRef::as_ref).filter(|t| t.trim() != NONE) {
            match Host::parse(t) {
                Ok(h) if hosts.contains(&h) => {}
                Ok(h) => hosts.push(h),
                Err(why) => wrong.push(why),
            }
        }
        (Hosts(hosts), wrong)
    }

    pub fn names(&self, host: &str, port: u16) -> bool {
        self.0.iter().any(|h| h.names(host, port))
    }

    pub fn has(&self, ip: IpAddr, port: u16) -> bool {
        self.0.iter().any(|h| h.has(ip, port))
    }

    /// Whether a host on this machine itself is let through.
    pub fn local(&self) -> bool {
        self.0.iter().any(|h| match &h.what {
            What::Name(n) => n == "localhost" || n.ends_with(".localhost"),
            What::Under(end) => end.ends_with(".localhost"),
            What::Net(ip, _) => ip.is_loopback(),
        })
    }

    pub fn add(&mut self, host: Host) {
        if !self.0.contains(&host) {
            self.0.push(host);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What both lists let through: the entries of each that the other has whole.
    pub fn narrowed(&self, by: &Hosts) -> Hosts {
        let mut both = Hosts::default();
        for (ours, theirs) in [(self, by), (by, self)] {
            for h in ours.0.iter().filter(|h| theirs.0.iter().any(|t| h.inside(t))) {
                both.add(h.clone());
            }
        }
        both
    }

    /// Whether this list lets something through that `other` does not.
    pub fn wider_than(&self, other: &Hosts) -> bool {
        self.0.iter().any(|h| !other.0.iter().any(|o| h.inside(o)))
    }

    /// The list as a setting's value: never empty, since an empty one is no list.
    pub fn written(&self) -> Vec<String> {
        if self.0.is_empty() { vec![NONE.into()] } else { self.0.iter().map(Host::to_string).collect() }
    }
}

/// A person's list narrowed by a project's, as a setting's value: the project's list alone where the person has none
/// (it only takes away then too), and the person's where the project's is empty.
pub fn narrow(person: &[String], project: &[String]) -> Vec<String> {
    if project.is_empty() {
        return person.to_vec();
    }
    let theirs = Hosts::parse(project).0;
    if person.is_empty() { theirs.written() } else { Hosts::parse(person).0.narrowed(&theirs).written() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(list: &[&str]) -> Hosts {
        let (h, wrong) = Hosts::parse(list);
        assert_eq!(wrong, Vec::<String>::new());
        h
    }

    #[test]
    fn a_name_is_itself_alone_and_a_star_is_every_name_under_it() {
        let h = hosts(&["example.com", "*.Example.org.", "api.test:8443"]);
        assert!(h.names("example.com", 443) && h.names("example.com", 80));
        for (no, port) in [
            ("example.com", 22),
            ("www.example.com", 443),
            ("badexample.com", 443),
            ("example.com.evil.net", 443),
            ("example.org", 443),
            ("badexample.org", 443),
            ("api.test", 443),
        ] {
            assert!(!h.names(no, port), "{no}:{port}");
        }
        assert!(h.names("a.example.org", 443) && h.names("a.b.example.org", 443));
        assert!(h.names("api.test", 8443));
    }

    #[test]
    fn an_address_and_a_network_are_compared_as_addresses() {
        let h = hosts(&["10.1.0.0/16", "192.168.1.5:8080", "::1", "[fd00::1]:9000"]);
        let ip = |t: &str| t.parse::<IpAddr>().expect("an address");
        assert!(h.has(ip("10.1.255.3"), 443) && h.has(ip("::ffff:10.1.2.3"), 443));
        assert!(!h.has(ip("10.2.0.1"), 443) && !h.has(ip("10.1.0.1"), 22));
        assert!(h.has(ip("192.168.1.5"), 8080) && !h.has(ip("192.168.1.5"), 80));
        assert!(h.has(ip("::1"), 80) && !h.has(ip("127.0.0.1"), 80), "each address for itself");
        assert!(h.has(ip("fd00::1"), 9000));
        // A name is never let through because an address is listed.
        assert!(!h.names("10.1.2.3", 443));
        assert!(h.local() && !hosts(&["10.1.0.0/16"]).local() && hosts(&["localhost:3000"]).local());
    }

    #[test]
    fn what_is_no_host_is_said_and_lets_nothing_through() {
        for bad in [
            "https://example.com",
            "example.com/path",
            "*",
            "*.com",
            "a*.example.com",
            "example.com:0",
            "example.com:https",
            "me@example.com",
            "10.0.0.0/0",
            "10.0.0.0/33",
            "exa mple.com",
            "bücher.example",
            "",
        ] {
            assert!(Host::parse(bad).is_err(), "{bad}");
        }
        let (h, wrong) = Hosts::parse(&["*"]);
        assert!(h.is_empty() && wrong.len() == 1);
        assert_eq!(h.written(), [NONE], "shut, not without a list");
    }

    #[test]
    fn an_entry_is_written_as_it_is_read() {
        for t in ["example.com", "*.example.com:8443", "10.1.0.0/16", "10.1.2.3:80", "::1", "[::1]:80", "[fd00::/8]:80"]
        {
            let h = Host::parse(t).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(h.to_string(), t);
            assert_eq!(Host::parse(&h.to_string()), Ok(h));
        }
    }

    #[test]
    fn a_project_narrows_the_persons_list_and_never_widens_it() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let person = v(&["*.example.com", "github.com", "10.0.0.0/8"]);
        assert_eq!(narrow(&person, &v(&["api.example.com", "evil.test"])), v(&["api.example.com"]));
        assert_eq!(narrow(&person, &v(&["*.example.com:443", "10.1.2.3"])), v(&["*.example.com:443", "10.1.2.3"]));
        // Wider than the person's: theirs stands.
        assert_eq!(narrow(&v(&["api.example.com"]), &v(&["*.example.com"])), v(&["api.example.com"]));
        // Nothing in common shuts the network; it does not take the list away.
        assert_eq!(narrow(&person, &v(&["evil.test"])), v(&[NONE]));
        assert_eq!(narrow(&person, &v(&["*"])), v(&[NONE]));
        // No list of the person's: the project's holds. An empty one of the project's changes nothing.
        assert_eq!(narrow(&[], &v(&["a.test"])), v(&["a.test"]));
        assert_eq!(narrow(&person, &[]), person);
        assert_eq!(narrow(&[], &[]), Vec::<String>::new());
        assert_eq!(narrow(&v(&["a.test"]), &v(&["a.test:22"])), v(&[NONE]), "another port is another place");
    }
}
