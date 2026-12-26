//! How the Arena this computer uses is reached (`phone_arena`), so that a phone need not be told by hand: its address, its
//! gateway's, the network address where the names are this computer's own, and the one CA trusted beside the system's.
//! Never the computer's key, nor anything else of its sign-in: a phone signs in with its own.

use std::net::{IpAddr, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use ca_core::Paths;
use ca_settings::{CaSource, Connection, Env};
use serde_json::{Value, json};
use url::Url;

use crate::phone::addresses;

/// How long the name is looked up: an answer without it serves too.
const LOOKS_UP: Duration = Duration::from_secs(4);

/// The most certificates the message holds.
const PEM: usize = 64 * 1024;

/// `phone_arena`.
pub async fn reached(paths: Paths) -> Value {
    let file = paths.credentials_file();
    let read = tokio::task::spawn_blocking(move || Connection::load(&file, &Env::from_process())).await;
    let Ok(Ok(c)) = read else {
        return json!({"type": "phone_arena", "error": "The computer's connection to Arena could not be read."});
    };
    let mut m = said(&c);
    let host = m["url"].as_str().and_then(|u| Url::parse(u).ok());
    if let Some(host) = host.and_then(|u| Some((u.host_str()?.to_string(), u.port_or_known_default()?))) {
        let looked = tokio::task::spawn_blocking(move || own_address(&host.0, host.1, &paths));
        if let Ok(Ok(Some(ip))) = tokio::time::timeout(LOOKS_UP, looked).await {
            m["address"] = json!(ip.to_string());
        }
    }
    m
}

/// What is said of a connection: made of these four and nothing else of it.
fn said(c: &Connection) -> Value {
    let Some(url) = c.url.as_deref().and_then(plain) else { return json!({"type": "phone_arena"}) };
    let name = Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string));
    let mut m = json!({"type": "phone_arena", "url": url, "name": name});
    if let Some(g) = c.gateway_url().as_deref().and_then(plain) {
        m["gateway"] = json!(g);
    }
    if let Some(ca) = &c.ca {
        match certificates(ca) {
            Some(pem) => m["ca"] = json!(pem),
            // Named for every program of the computer's: mostly the system's own CAs, which a phone has of its own.
            None if c.ca_source == Some(CaSource::SslCertFile) => {}
            None => return json!({"type": "phone_arena", "error": "The CA's file could not be read."}),
        }
    }
    m
}

/// An address without a name, a password or a question in it.
fn plain(address: &str) -> Option<String> {
    let mut u = Url::parse(address).ok().filter(Url::has_host)?;
    let _ = (u.set_username(""), u.set_password(None));
    u.set_query(None);
    u.set_fragment(None);
    Some(u.to_string().trim_end_matches('/').to_string())
}

/// The certificates of a PEM file and nothing else that lies in it: a key may stand beside them.
fn certificates(file: &Path) -> Option<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = String::from_utf8_lossy(&std::fs::read(file).ok()?).into_owned();
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(BEGIN) {
        rest = &rest[at + BEGIN.len()..];
        let Some(end) = rest.find(END) else { break };
        let body: Vec<&str> = rest[..end].lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        rest = &rest[end + END.len()..];
        if !body.iter().all(|l| l.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))) {
            return None;
        }
        out += &format!("{BEGIN}\n{}\n{END}\n", body.join("\n"));
    }
    // Longer than the message holds, it would come cut and be no certificate.
    (!out.is_empty() && out.len() <= PEM).then_some(out)
}

/// The numbers of the CA this computer trusts for its Arena beside the system's, as the app shows the one of a CA it does
/// not know and as openssl writes them: the SHA-256 of each certificate of its file. None where it has no such CA.
pub fn ca_numbers(paths: &Paths) -> Vec<String> {
    let Ok(c) = Connection::load(&paths.credentials_file(), &Env::from_process()) else { return Vec::new() };
    if c.ca_source == Some(CaSource::SslCertFile) {
        // The system's own, which a phone has of its own.
        return Vec::new();
    }
    c.ca.as_deref().and_then(certificates).map_or_else(Vec::new, |pem| numbers(&pem))
}

fn numbers(pem: &str) -> Vec<String> {
    use base64::Engine as _;
    use sha2::Digest as _;
    let bodies = pem.split("-----BEGIN CERTIFICATE-----").skip(1).filter_map(|c| c.split("-----END").next());
    let der = bodies.filter_map(|b| {
        let body: String = b.split_whitespace().collect();
        base64::engine::general_purpose::STANDARD.decode(body).ok()
    });
    let number =
        |der: Vec<u8>| sha2::Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
    der.map(number).collect()
}

/// The address a phone reaches the Arena's names at, when they lead to this computer itself: here `127.0.0.1` stands in
/// its list of names, which a phone has not.
fn own_address(host: &str, port: u16, paths: &Paths) -> Option<IpAddr> {
    let found: Vec<IpAddr> = (host, port).to_socket_addrs().ok()?.map(|a| a.ip().to_canonical()).collect();
    let here = addresses::here();
    let own = |ip: &IpAddr| ip.is_loopback() || here.iter().any(|(_, a)| a.to_canonical() == *ip);
    // One that others reach it by is no secret of this computer's, and the phone finds it by the name.
    if found.is_empty() || !found.iter().all(own) {
        return None;
    }
    if let Some(ip) = found.iter().find(|ip| !ip.is_loopback()) {
        return Some(*ip);
    }
    let listen = crate::phone::door::settings(paths).ide("phone.listen", None);
    let listen: Vec<String> =
        listen.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    addresses::chosen(&here, &listen).listen.into_iter().next()
}

#[cfg(test)]
mod tests {
    use ca_core::Secret;
    use ca_settings::ProviderEntry;

    use super::*;

    const CERT: &str = "-----BEGIN CERTIFICATE-----\nTUlJQg==\n-----END CERTIFICATE-----\n";

    /// The number is the one openssl says of the file, and of each certificate in it.
    #[test]
    fn a_cas_number_is_written_as_the_app_shows_it() {
        let ca = concat!(env!("CARGO_MANIFEST_DIR"), "/../ca-net/tests/certs/ca.pem");
        let pem = certificates(Path::new(ca)).expect("a certificate");
        assert_eq!(
            numbers(&pem),
            ["D9:83:12:54:87:5F:51:15:61:21:64:7C:C0:03:75:94:50:D1:83:4F:54:AD:99:BC:AF:B8:22:70:BA:FA:32:98"]
        );
        assert_eq!(numbers(&format!("{pem}{CERT}")).len(), 2);
        assert!(numbers("").is_empty());
    }

    /// Every field of the connection holds a mark; one that is added to it does not compile here until it has one too.
    #[test]
    fn nothing_of_the_sign_in_is_told_to_a_phone_whatever_the_connection_holds() {
        let dir = tempfile::tempdir().expect("folder");
        let ca = dir.path().join("MARK-ca.pem");
        let key = "-----BEGIN PRIVATE KEY-----\nMARKkey\n-----END PRIVATE KEY-----\n";
        std::fs::write(&ca, format!("MARK-note\n{key}{CERT}{key}{CERT}")).expect("written");
        let provider = ProviderEntry {
            kind: Some("MARK-kind".into()),
            url: Some("https://MARK-provider".into()),
            api_key: Some(Secret::new("MARK-provider-key")),
            models: vec!["MARK-model".into()],
            context: Some(1),
            cache: Some("MARK-cache".into()),
            key_from_env: true,
            from_env: true,
        };
        let c = Connection {
            url: Some("https://MARK-user:MARK-pass@llm.example/?k=MARK-q#MARK-f".into()),
            api_key: Some(Secret::new("MARK-key")),
            gateway: Some("https://MARK-user:MARK-pass@gateway.llm.example/v1".into()),
            mcp_url: Some("https://MARK-mcp".into()),
            core_intel_url: Some("https://MARK-intel".into()),
            ca: Some(ca.clone()),
            account: Some("MARK-account".into()),
            providers: [("MARK-name".to_string(), provider)].into(),
            ca_source: Some(CaSource::SavedLogin),
            ca_note: Some("MARK-note".into()),
        };
        let m = said(&c);
        assert!(!m.to_string().to_uppercase().contains("MARK"), "{m}");
        assert_eq!(
            m,
            json!({"type": "phone_arena", "url": "https://llm.example", "gateway": "https://gateway.llm.example",
                "name": "llm.example", "ca": format!("{CERT}{CERT}")})
        );
        // A file that is there and holds no certificate, and one that is not there: said without its place.
        std::fs::write(&ca, key).expect("written");
        assert_eq!(said(&c), json!({"type": "phone_arena", "error": "The CA's file could not be read."}));
        let system =
            Connection { ca_source: Some(CaSource::SslCertFile), ca: Some(ca.clone()), ..Connection::default() };
        let system = Connection { url: Some("https://llm.example".into()), ..system };
        assert_eq!(
            said(&system),
            json!({"type": "phone_arena", "url": "https://llm.example", "name": "llm.example",
            "gateway": "https://gateway.llm.example"})
        );
        std::fs::remove_file(&ca).expect("away");
        assert_eq!(said(&c), json!({"type": "phone_arena", "error": "The CA's file could not be read."}));
        assert_eq!(said(&Connection::default()), json!({"type": "phone_arena"}));
    }

    #[test]
    fn a_name_that_is_this_computer_is_told_with_the_address_phones_reach_it_at() {
        let dir = tempfile::tempdir().expect("folder");
        let paths = Paths::under(dir.path());
        std::fs::create_dir_all(&paths.config).expect("config");
        std::fs::write(paths.settings_file(), r#"{"phone.listen": ["127.0.0.1"]}"#).expect("settings");
        assert_eq!(own_address("localhost", 443, &paths), Some("127.0.0.1".parse().expect("ip")));
        // Of the documentation's: nobody's, and so not this computer's.
        assert_eq!(own_address("192.0.2.7", 443, &paths), None);
    }
}
