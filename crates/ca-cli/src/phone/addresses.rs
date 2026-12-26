//! Which of the computer's addresses phones are answered on (`phone.listen`; empty: the private ones, the networks at
//! home and a VPN's), looked at once a minute while on. `ca_pty::addresses` names them on Linux and macOS.
//!
//! - Each address is listened on by itself, never all of them at once: a network that comes later is not answered on by
//!   accident. A public address is answered on only when the person names that very address in `phone.listen`: some
//!   networks at home and at work have numbers that are not theirs (172.10.x), and nothing here can tell those apart.
//! - The networks between this computer and its containers and virtual machines are left out by their names: who calls
//!   there is code in a box and never a phone. `phone.listen` may name one (by its name or its address).
//! - Windows has no list that says which network an address is on. There only the ways out are listened on: the address
//!   from which this computer would speak to the internet and to a Tailscale network. The others are named as left out,
//!   for the person to put into `phone.listen`.

use std::net::IpAddr;
#[cfg(any(windows, test))]
use std::net::UdpSocket;

/// What is to be listened on, and what was passed over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    /// In the order a phone tries them.
    pub listen: Vec<IpAddr>,
    /// Private addresses that are not answered on, with their network where it is known.
    pub left: Vec<String>,
    /// Addresses that count as public, with nothing private beside them: for the person to name one, when the network is
    /// their own.
    pub public: Vec<IpAddr>,
    /// What of `phone.listen` cannot be used, in words.
    pub wrong: Vec<String>,
}

/// The most of them that are told.
const PUBLIC: usize = 8;

/// The networks that lead into containers and virtual machines, by how their names begin.
const BOXES: [&str; 12] =
    ["docker", "br-", "veth", "virbr", "vnet", "lxc", "lxd", "podman", "cni", "vboxnet", "vmnet", "bridge1"];

/// Whether an address is one of a home's, an office's or a VPN's own, reached by nobody outside them.
pub fn private(ip: IpAddr) -> bool {
    match ip {
        // 100.64/10 is what Tailscale gives.
        IpAddr::V4(a) => a.is_private() || (a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 0x40),
        IpAddr::V6(a) => a.is_unique_local(),
    }
}

/// Whether an address could be one others reach this computer at, though it is not a private one.
fn reached(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && match ip {
            IpAddr::V4(a) => !a.is_link_local() && !a.is_broadcast(),
            IpAddr::V6(a) => !a.is_unicast_link_local(),
        }
}

/// The addresses chosen from the computer's own (`here`, each with its network's name, empty where that is not known),
/// by `phone.listen`.
pub fn chosen(here: &[(String, IpAddr)], listen: &[String]) -> Chosen {
    let mut out = Chosen::default();
    let listen: Vec<&str> = listen.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if listen.is_empty() {
        for (network, ip) in here.iter().filter(|(_, ip)| private(*ip)) {
            if network.is_empty() || boxed(network) {
                out.left.push(if network.is_empty() { ip.to_string() } else { format!("{ip} ({network})") });
            } else {
                out.listen.push(*ip);
            }
        }
        if out.listen.is_empty() {
            // One of IPv6 is public in every home: naming that one is never what helps.
            let open = |(network, ip): &&(String, IpAddr)| {
                ip.is_ipv4() && !private(*ip) && reached(*ip) && !boxed(network) && !network.is_empty()
            };
            out.public = here.iter().filter(open).map(|(_, ip)| *ip).take(PUBLIC).collect();
        }
    }
    for named in listen {
        // An address may be named that is not there now (a VPN that is off): it is tried at each look.
        let found: Vec<IpAddr> = match named.parse::<IpAddr>() {
            Ok(ip) => vec![ip.to_canonical()],
            Err(_) => here.iter().filter(|(network, _)| network == named).map(|(_, ip)| *ip).collect(),
        };
        if found.is_empty() {
            out.wrong.push(format!("phone.listen: {named} is no address, and no network of this computer now."));
        }
        // The computer itself, when it is named: a line brought here some other way ends there. A public address is the
        // person's word only when it is named itself and is this computer's: a network's name does not say it.
        let itself = named.parse::<IpAddr>().is_ok();
        let good = |ip: &IpAddr| {
            private(*ip) || ip.is_loopback() || itself && reached(*ip) && here.iter().any(|(_, own)| own == ip)
        };
        if !found.is_empty() && !found.iter().any(good) {
            out.wrong.push(if itself {
                format!("phone.listen: {named} is not a private address, and not one of this computer's.")
            } else {
                format!(
                    "phone.listen: {named} has no private address. If the network is your own, name the address itself."
                )
            });
        }
        out.listen.extend(found.into_iter().filter(good));
    }
    out.listen.sort_by_key(|ip| (order(*ip), *ip));
    out.listen.dedup();
    out
}

/// A phone at home finds the computer by the first ones; the addresses of a VPN work from everywhere and come next.
fn order(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(a) if a.octets()[0] == 192 => 0,
        IpAddr::V4(a) if a.is_private() => 1,
        IpAddr::V4(_) => 2,
        IpAddr::V6(_) => 3,
    }
}

fn boxed(network: &str) -> bool {
    // `bridge100` and above are macOS' for virtual machines; `bridge0` is its Thunderbolt one.
    BOXES.iter().any(|b| network.starts_with(b))
}

/// The computer's addresses now.
#[cfg(unix)]
pub fn here() -> Vec<(String, IpAddr)> {
    ca_pty::addresses::addresses().unwrap_or_default()
}

/// The computer's addresses now: the ways out, named so, then the others with no name.
#[cfg(windows)]
pub fn here() -> Vec<(String, IpAddr)> {
    let out = ways_out();
    // Windows answers an empty name with every address this computer has.
    let all = std::net::ToSocketAddrs::to_socket_addrs(&("", 0)).map(|a| a.collect::<Vec<_>>()).unwrap_or_default();
    let others = all.into_iter().map(|a| a.ip()).filter(|ip| !out.iter().any(|(_, o)| o == ip));
    let others: Vec<(String, IpAddr)> = others.map(|ip| (String::new(), ip)).collect();
    out.into_iter().chain(others).collect()
}

/// The addresses this computer would speak from to the internet and to a Tailscale network. A UDP socket that is
/// "connected" asks the system for the way and sends nothing.
#[cfg(any(windows, test))]
fn ways_out() -> Vec<(String, IpAddr)> {
    // An address of the documentation's, which nobody has, and Tailscale's own.
    let ways = [
        ("way out", "0.0.0.0:0", "192.0.2.1:9"),
        ("VPN", "0.0.0.0:0", "100.100.100.100:9"),
        ("way out", "[::]:0", "[2001:db8::1]:9"),
    ];
    let mut out: Vec<(String, IpAddr)> = Vec::new();
    for (name, from, to) in ways {
        let at = UdpSocket::bind(from).and_then(|s| {
            s.connect(to)?;
            s.local_addr()
        });
        if let Ok(at) = at
            && !at.ip().is_unspecified()
            && !out.iter().any(|(_, ip)| *ip == at.ip())
        {
            out.push((name.to_string(), at.ip()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    fn here(all: &[(&str, &str)]) -> Vec<(String, IpAddr)> {
        all.iter().map(|(n, a)| (n.to_string(), ip(a))).collect()
    }

    fn listen(all: &[(&str, &str)], named: &[&str]) -> Chosen {
        chosen(&here(all), &named.iter().map(|n| n.to_string()).collect::<Vec<_>>())
    }

    const ALL: &[(&str, &str)] = &[
        ("lo", "127.0.0.1"),
        ("lo", "::1"),
        ("eth0", "203.0.113.7"),
        ("eth0", "2001:db8::7"),
        ("eth0", "fe80::1"),
        ("eth0", "169.254.3.4"),
        ("tailscale0", "100.101.102.103"),
        ("tailscale0", "fd7a:115c:a1e0::1"),
        ("wg0", "10.8.0.2"),
        ("wlan0", "192.168.1.20"),
        ("docker0", "172.17.0.1"),
        ("br-1a2b", "172.18.0.1"),
        ("veth12", "10.0.3.1"),
        ("virbr0", "192.168.122.1"),
    ];

    #[test]
    fn phones_are_answered_at_home_and_in_a_vpn_and_on_no_public_address_by_itself() {
        let c = listen(ALL, &[]);
        let want = ["192.168.1.20", "10.8.0.2", "100.101.102.103", "fd7a:115c:a1e0::1"].map(ip);
        assert_eq!(c.listen, want);
        assert_eq!(
            c.left,
            ["172.17.0.1 (docker0)", "172.18.0.1 (br-1a2b)", "10.0.3.1 (veth12)", "192.168.122.1 (virbr0)"]
        );
        assert!(c.wrong.is_empty() && c.public.is_empty());
        for no in ["100.63.0.1", "100.128.0.1", "172.32.0.1", "0.0.0.0", "::", "11.0.0.1", "8.8.8.8", "fe80::1"] {
            assert!(!private(ip(no)), "{no}");
        }
    }

    #[test]
    fn the_person_names_fewer_or_others() {
        assert_eq!(listen(ALL, &["192.168.1.20"]).listen, [ip("192.168.1.20")]);
        assert_eq!(listen(ALL, &["wg0", " docker0 "]).listen, [ip("10.8.0.2"), ip("172.17.0.1")]);
        assert_eq!(listen(ALL, &["127.0.0.1"]).listen, [ip("127.0.0.1")]);
        // Of a network with a public address the private ones alone.
        assert_eq!(listen(&[("e", "8.8.8.8"), ("e", "10.1.1.1")], &["e"]).listen, [ip("10.1.1.1")]);
        // A public one is named itself and is this computer's, or it is not listened on.
        assert_eq!(listen(ALL, &["203.0.113.7"]).listen, [ip("203.0.113.7")]);
        for public in ["203.0.113.8", "0.0.0.0", "::", "eth0", "::ffff:8.8.8.8", "169.254.3.4", "fe80::1", "224.0.0.1"]
        {
            let c = listen(ALL, &[public]);
            assert!(c.listen.is_empty() && c.wrong.len() == 1, "{public}: {c:?}");
        }
        let c = listen(ALL, &["wg7"]);
        assert!(c.listen.is_empty() && c.wrong[0].contains("wg7"), "{c:?}");
        // A VPN that is off: tried again at each look.
        assert_eq!(listen(&[], &["10.9.9.9"]).listen, [ip("10.9.9.9")]);
    }

    #[test]
    fn a_network_at_home_with_numbers_that_count_as_public_is_offered_and_answered_on_once_it_is_named() {
        let all = [("lo", "127.0.0.1"), ("enp4s0", "172.10.0.225"), ("enp4s0", "2001:db8::7"), ("br-1", "172.18.0.1")];
        let c = listen(&all, &[]);
        assert_eq!((c.listen, c.public), (vec![], vec![ip("172.10.0.225")]));
        let c = listen(&all, &["172.10.0.225"]);
        assert_eq!((c.listen, c.public, c.wrong), (vec![ip("172.10.0.225")], vec![], vec![]));
        // With a private address beside it, nothing has to be asked.
        assert!(listen(&[("e", "172.10.0.225"), ("wg0", "10.8.0.2")], &[]).public.is_empty());
    }

    #[test]
    fn an_address_whose_network_nobody_can_name_is_said_and_not_answered_on() {
        // As Windows tells them.
        let c = listen(&[("way out", "192.168.1.20"), ("", "172.29.0.1"), ("", "8.8.8.8")], &[]);
        assert_eq!((c.listen, c.left), (vec![ip("192.168.1.20")], vec!["172.29.0.1".to_string()]));
        assert!(ways_out().iter().all(|(name, ip)| !name.is_empty() && !ip.is_unspecified()));
        // This computer's own, by whichever way its system has: each an address one can listen on.
        assert!(super::here().iter().all(|(_, ip)| !ip.is_unspecified() && !ip.is_multicast()));
    }
}
