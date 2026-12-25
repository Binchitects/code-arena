//! This computer's own addresses, each with the name of the network it is on: what a phone on the home network or the
//! VPN can reach it by. Asked of the system (`getifaddrs`); on Windows there is no answer here (who asks finds the
//! address of the way out by itself).

use std::net::IpAddr;

/// Each address of a network that is up, with that network's name (`eth0`, `wlan0`, `tailscale0`).
#[cfg(unix)]
pub fn addresses() -> std::io::Result<Vec<(String, IpAddr)>> {
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: the call fills `first` with a list of its own, given back below by `freeifaddrs`, once.
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut out = Vec::new();
    let mut at = first;
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list, which lives until `freeifaddrs`; its name is a C string.
        let (entry, name) = unsafe { (&*at, std::ffi::CStr::from_ptr((*at).ifa_name)) };
        at = entry.ifa_next;
        if entry.ifa_addr.is_null() || entry.ifa_flags & (libc::IFF_UP as libc::c_uint) == 0 {
            continue;
        }
        // SAFETY: an address begins with its family, and is as long as its family says. It is read unaligned, as
        // nothing promises where the system put it.
        let ip = unsafe {
            match i32::from((*entry.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let a = entry.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                    IpAddr::from(a.sin_addr.s_addr.to_ne_bytes())
                }
                libc::AF_INET6 => {
                    IpAddr::from(entry.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned().sin6_addr.s6_addr)
                }
                _ => continue,
            }
        };
        out.push((name.to_string_lossy().into_owned(), ip));
    }
    // SAFETY: the list `getifaddrs` gave, and nothing of it is used after.
    unsafe { libc::freeifaddrs(first) };
    Ok(out)
}

#[cfg(windows)]
pub fn addresses() -> std::io::Result<Vec<(String, IpAddr)>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn this_computer_names_its_own_loopback() {
        let all = super::addresses().expect("asked");
        assert!(all.iter().any(|(name, ip)| ip.is_loopback() && name.starts_with("lo")), "{all:?}");
    }
}
