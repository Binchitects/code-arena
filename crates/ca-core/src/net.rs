//! Links, as both the window and its process read them.

/// The port of a link to a machine's own localhost (`http://localhost:3000/x`, `127.0.0.1`, `0.0.0.0`, `[::1]`,
/// `*.localhost`): the one it names, or its scheme's (80, 443) when it names none. None for any other link.
pub fn local_port(url: &str) -> Option<u16> {
    let (rest, default) = match url.strip_prefix("http://") {
        Some(r) => (r, 80),
        None => (url.strip_prefix("https://")?, 443),
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (h, after) = inner.split_once(']')?;
        match after {
            "" => (h, None),
            a => (h, Some(a.strip_prefix(':')?)),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    let host = host.to_ascii_lowercase();
    let local =
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | "::") || host.ends_with(".localhost");
    if !local {
        return None;
    }
    match port {
        None => Some(default),
        Some(p) => p.parse().ok().filter(|p| *p > 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_to_the_machine_s_own_localhost_have_a_local_port() {
        assert_eq!(local_port("http://127.0.0.1:5173"), Some(5173));
        assert_eq!(local_port("https://[::1]:8443/x"), Some(8443));
        assert_eq!(local_port("http://app.localhost:3000/"), Some(3000));
        assert_eq!(local_port("http://0.0.0.0:8000"), Some(8000));
        assert_eq!(local_port("http://user@LOCALHOST:9/"), Some(9));
        // No port: the scheme's own, so the link is the host's all the same and never this machine's.
        assert_eq!(local_port("http://localhost/"), Some(80));
        assert_eq!(local_port("https://localhost/x"), Some(443));
        assert_eq!(local_port("http://[::1]/"), Some(80));
        assert_eq!(local_port("https://example.com:3000/"), None);
        assert_eq!(local_port("https://example.com/"), None);
        assert_eq!(local_port("http://localhost:0/"), None);
        assert_eq!(local_port("http://localhost:x/"), None);
        assert_eq!(local_port("file:///tmp/x"), None);
    }
}
