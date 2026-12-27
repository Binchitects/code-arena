//! The way to an Arena in somebody's own network: its IP address, and a certificate the person gives for it.
//!
//! What the person set goes before what a paired computer knows of the same Arena, and both before what the phone
//! knows by itself. A certificate counts for this one Arena's two names: it goes into the clients of
//! [`Place`] and nowhere else.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_net::way;
use rustls::CertificateError;
use rustls::pki_types::ServerName;
use serde_json::{Value, json};

use super::cert::{self, Cert, Counts};
use super::{NoPlace, Place, Seen, host_of, look, signin};
use crate::words::arena as words;
use crate::{Core, Zeroizing};

/// How long the computer, or one handshake, is waited for.
const SOON: Duration = Duration::from_secs(15);

/// What is in memory alone: nothing of it counts before a sign-in with it worked, or the settings' own try.
#[derive(Default)]
pub(super) struct Given {
    /// A certificate that was read, while the person looks at it.
    looks: Option<Cert>,
    /// One they said yes to.
    chosen: Option<Cert>,
    /// What the paired computer said last of its Arena.
    pub computer: Option<Place>,
}

impl Given {
    /// The screen was left, or what was given is in use now.
    pub fn leave(&mut self) {
        (self.looks, self.chosen) = (None, None);
    }
}

impl Place {
    /// The certificate given for it, or the first of a computer's.
    pub fn cert(&self) -> Option<Cert> {
        match (&self.own, &self.ca) {
            (Some(der), _) => Cert::of(der),
            (None, Some(pem)) => cert::first(pem).map(Cert::as_ca),
            (None, None) => None,
        }
    }

    /// The person trusts this one for it.
    pub fn trusts(&mut self, cert: &Cert) {
        self.holds(cert);
        self.mine_cert = true;
    }

    /// This one counts for it, as what it is.
    fn holds(&mut self, cert: &Cert) {
        (self.ca, self.own) = match cert.counts {
            Counts::Ca => (Some(cert.pem()), None),
            Counts::Own => (None, Some(cert.der.clone())),
        };
    }

    fn takes_cert(&mut self, from: &Place) {
        (self.ca, self.own, self.mine_cert) = (from.ca.clone(), from.own.clone(), from.mine_cert);
    }
}

/// `shell_place`, `shell_cert`, `shell_cert_use`, `shell_cert_none`, `shell_connection`.
pub async fn shell(core: &Arc<Core>, m: &Value, secret: Option<Zeroizing<Vec<u8>>>) {
    match m["type"].as_str().unwrap_or("") {
        "shell_place" => {
            let own = core.arena.state();
            core.calls.shell(&place_told(&own.given, m["url"].as_str().unwrap_or("")));
        }
        "shell_cert" => {
            let read = cert::given(secret.as_deref().map_or(&[][..], Vec::as_slice));
            drop(secret);
            let mut state = core.arena.state();
            let place = the_place(&state.given, m["url"].as_str().unwrap_or("")).ok();
            state.given.looks = None;
            let m = match read {
                Ok(cert) => {
                    let m = cert_told(&cert, place.as_ref(), core.clock.now());
                    state.given.looks = Some(cert);
                    m
                }
                Err(no) => json!({"type": "show_cert", "state": "refused", "text": no.text()}),
            };
            core.calls.shell(&m);
        }
        "shell_cert_use" => {
            let now = core.clock.now();
            let given = &mut core.arena.state().given;
            let looks = given.looks.take_if(|c| m["sha256"] == c.sha256().as_str());
            if m["use"] == "yes"
                && let Some(cert) = looks.filter(|c| c.is_valid(now))
            {
                given.chosen = Some(cert);
            }
        }
        "shell_cert_none" => core.arena.state().given.leave(),
        _ => {
            let screen = {
                let mut state = core.arena.state();
                state.screens += 1;
                state.screens
            };
            let (own, m) = (core.clone(), m.clone());
            core.run(async move {
                let told = match changed(&own, &m, screen).await {
                    Ok(Some(text)) => json!({"type": "show_connection", "state": "ok", "text": text}),
                    Ok(None) => return,
                    Err(text) => json!({"type": "show_connection", "state": "failed", "text": text}),
                };
                {
                    let state = own.arena.state();
                    if state.screens == screen {
                        own.calls.shell(&told);
                    }
                }
                crate::page::settings(&own).await;
            });
        }
    }
}

/// The Arena a person writes the name of: with its computer's own gateway when that is known.
fn the_place(given: &Given, url: &str) -> Result<Place, NoPlace> {
    match (Place::of(url, None), &given.computer) {
        (Ok(typed), Some(k)) if is_that_of(k, &typed) => Ok(k.clone()),
        (typed, _) => typed,
    }
}

/// Whether the computer's Arena is the one that was typed: its port too, when one was.
fn is_that_of(known: &Place, typed: &Place) -> bool {
    let (host, port) = host_of(&typed.url);
    let of = host_of(&known.url);
    host.eq_ignore_ascii_case(of.0) && port.is_none_or(|p| p == of.1.unwrap_or(443))
}

/// `show_place`: the two names, or why there are none.
fn place_told(given: &Given, url: &str) -> Value {
    match the_place(given, url) {
        Ok(place) => {
            let [name, gateway] = place.hosts();
            // One that was chosen before the address was there.
            let cert = given.chosen.as_ref().and_then(|c| c.is_not_for(&place));
            json!({"type": "show_place", "url": url, "name": name, "gateway": gateway, "cert": cert})
        }
        Err(e) => {
            json!({"type": "show_place", "url": url, "text": words::no_place(e), "number": number_in(url)})
        }
    }
}

/// The IP address somebody wrote where a name belongs.
fn number_in(url: &str) -> Option<String> {
    let whole = url.trim();
    let host = host_of(whole).0;
    let number = |t: &str| t.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().ok();
    number(whole).or_else(|| number(host)).map(|a| a.to_string())
}

/// `show_cert` for one that was read: what it is, and whether it can be this Arena's.
fn cert_told(cert: &Cert, place: Option<&Place>, now: i64) -> Value {
    let valid = cert.is_valid(now);
    let mut m = json!(shown(cert));
    m["type"] = json!("show_cert");
    m["state"] = json!(if valid { "look" } else { "not_valid" });
    if !valid {
        m["text"] = json!(words::NOT_VALID_TODAY);
        return m;
    }
    if let Some(place) = place {
        let [name, gateway] = place.hosts();
        let not = cert.is_not_for(place);
        // A CA is for whatever it vouches for: both, as far as anybody can say now. One there is a doubt about is for
        // neither, so that it is shown as a warning.
        m["names"] = match cert.counts {
            Counts::Ca if not.is_none() => json!([name, gateway]),
            Counts::Ca => json!([]),
            Counts::Own => json!(cert.names(place)),
        };
        m["text"] = json!(not.unwrap_or_else(|| words::counts_for(name, gateway)));
    }
    m
}

/// A certificate as the shell shows it: its bytes too, of which the shell reads names and date with Android's reader.
fn shown(cert: &Cert) -> Value {
    json!({
        "sha256": cert.sha256(), "name": cert.name(), "until": cert.until(), "kind": cert.counts.word(),
        "der": STANDARD.encode(&cert.der),
    })
}

/// Address, gateway and certificate of a place for the shell; `from` when a computer brought all of it that is there, and
/// `offer` when that computer has a certificate that is not used.
pub(super) fn told(place: &Place, computer: Option<&Place>) -> Value {
    let cert = place.cert();
    let (address, theirs) = (place.address.is_some(), !place.mine_cert || cert.is_none());
    let theirs = (address || cert.is_some()) && theirs && !(address && place.mine_address);
    let offer = match computer.filter(|k| k.host() == place.host()) {
        Some(k) => k.cert().filter(|c| Some(c) != cert.as_ref()).and(k.from.as_ref()),
        // It does not answer now, and what it brought was taken away: it is asked when the person wants it back.
        None => place.from.as_ref().filter(|_| place.mine_cert && cert.is_none()),
    };
    // Whose the certificate is, by itself: the address beside it may be the person's.
    let cert = cert.as_ref().map(|c| {
        let mut m = shown(c);
        m["from"] = json!(place.from.as_ref().filter(|_| !place.mine_cert));
        m
    });
    json!({
        "address": place.address.map(|a| a.to_string()), "gateway": place.hosts()[1],
        "cert": cert, "from": place.from.as_ref().filter(|_| theirs), "offer": offer,
    })
}

/// Whether `cert` in a line is the number of one, and not one of its words.
pub(super) fn is_a_number(cert: &str) -> bool {
    cert.len() == 64 && cert.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Where the typed name is. What the paired computer knows of the same Arena is taken with it: its gateway, its IP
/// address and its CA, never its key.
pub(super) async fn place(core: &Arc<Core>, m: &Value) -> Result<Place, String> {
    let typed = Place::of(m["url"].as_str().unwrap_or(""), None).map_err(words::no_place);
    from_computer(core).await;
    let before = signin::account(core).await;
    let given = &core.arena.state().given;
    let typed = typed?;
    let computer = given.computer.as_ref().filter(|k| is_that_of(k, &typed));
    let url = computer.map_or(typed.url.as_str(), |k| k.url.as_str());
    let before = before.as_ref().map(|a| &a.place).filter(|p| p.url == url);
    let base = computer.or(before).unwrap_or(&typed);
    merged(base, m, computer, before, given.chosen.as_ref())
}

/// What the form begins with: the sign-in there is, with what its computer knows by now; else the computer's.
pub(super) fn known(computer: Option<&Place>, before: Option<&Place>) -> Option<Place> {
    let Some(before) = before else { return computer.cloned() };
    let computer = computer.filter(|k| k.host() == before.host());
    merged(computer.unwrap_or(before), &Value::Null, computer, Some(before), None).ok()
}

/// The way to `base`, by name and gateway: of its address and its certificate each what is said now (`address`, `cert`),
/// else what the person set before, else the computer's, else what was used until now.
fn merged(
    base: &Place,
    m: &Value,
    computer: Option<&Place>,
    before: Option<&Place>,
    chosen: Option<&Cert>,
) -> Result<Place, String> {
    let mut place = Place { url: base.url.clone(), gateway: base.gateway.clone(), ..Place::default() };
    place.from = computer.and_then(|k| k.from.clone()).or_else(|| before.and_then(|b| b.from.clone()));

    let kept = before.filter(|b| b.mine_address).or(computer).or(before);
    match m["address"].as_str().map(str::trim) {
        None => {
            if let Some(kept) = kept {
                (place.address, place.mine_address) = (kept.address, kept.mine_address);
            }
        }
        Some(said) => {
            let said = match said.trim_start_matches('[').trim_end_matches(']') {
                "" => None,
                number => Some(number.parse().map_err(|_| words::BAD_NETWORK_ADDRESS.to_string())?),
            };
            place.address = said;
            // As it stood in the form already: then it is still whose it was.
            place.mine_address = match computer.or(before) {
                Some(there) if there.address == said => there.mine_address,
                _ => true,
            };
        }
    }

    match m["cert"].as_str() {
        None | Some("keep") => {
            if let Some(kept) = before.filter(|b| b.mine_cert).or(computer).or(before) {
                place.takes_cert(kept);
            }
        }
        Some("none") => place.mine_cert = true,
        Some("theirs") => {
            let computer = computer.filter(|k| k.ca.is_some() || k.own.is_some());
            place.takes_cert(computer.ok_or_else(|| words::computer_silent(place.from.as_deref()))?);
        }
        Some(number) => {
            let is_it = |c: &Cert| c.sha256().eq_ignore_ascii_case(number);
            let there = [computer, before].into_iter().flatten().find(|p| p.cert().as_ref().is_some_and(is_it));
            match (chosen.filter(|c| is_it(c)), there) {
                (Some(cert), _) => place.trusts(cert),
                (None, Some(there)) => place.takes_cert(there),
                (None, None) => return Err(words::ADD_IT_AGAIN.into()),
            }
        }
    }
    Ok(place)
}

/// The Arena of the paired computer, when it answers now; remembered until it says another.
pub(super) async fn from_computer(core: &Arc<Core>) -> Option<Place> {
    if !core.line.can("arena") {
        return None;
    }
    let answer = tokio::time::timeout(SOON, core.line.ask(json!({"type": "phone_arena"}))).await.ok()?.ok()?;
    let mut place = said_by_computer(&answer)?;
    place.from = Some(core.line.name());
    core.arena.state().given.computer = Some(place.clone());
    Some(place)
}

/// A computer was taken off this phone: what it said of its Arena is asked again, of the one that is there now.
pub fn left(core: &Core) {
    core.arena.state().given.computer = None;
}

/// Asks the computer for the settings, where a phone is signed in: whether it said another thing than was known.
pub async fn asked(core: &Arc<Core>) -> bool {
    if signin::account(core).await.is_none() {
        return false;
    }
    let before = core.arena.state().given.computer.clone();
    from_computer(core).await.is_some_and(|now| Some(now) != before)
}

/// What the computer says of its Arena (`phone_arena`). One it cannot say anything about has no address.
pub(super) fn said_by_computer(m: &Value) -> Option<Place> {
    let mut place = Place::of(m["url"].as_str()?, m["gateway"].as_str()).ok()?;
    place.address = m["address"].as_str().and_then(|a| a.parse().ok());
    // The one of it that is shown, and nothing beside it.
    if let Some(cert) = m["ca"].as_str().and_then(|pem| cert::brought(pem.as_bytes())) {
        place.holds(&cert);
    }
    Some(place)
}

/// `shell_connection`: the way to the Arena this phone is signed in to is another one from now on, once both its names
/// answered on it, or when the person keeps it `anyway`. None: the screen was left meanwhile, and nothing changed.
async fn changed(core: &Arc<Core>, m: &Value, screen: u64) -> Result<Option<String>, String> {
    let account = signin::account(core).await.ok_or(words::NOT_SIGNED_IN)?;
    if m["cert"] == "theirs" {
        from_computer(core).await;
    }
    let place = {
        let given = &core.arena.state().given;
        let computer = given.computer.as_ref().filter(|k| k.host() == account.place.host());
        let mut place = merged(&account.place, m, computer, Some(&account.place), given.chosen.as_ref())?;
        // As it is: what the computer says of it meanwhile is shown as an offer, and counts once the person takes it.
        if matches!(m["cert"].as_str(), None | Some("keep")) {
            place.takes_cert(&account.place);
        }
        place
    };
    let text = if m["anyway"] == true {
        words::KEPT_UNTRIED.to_string()
    } else {
        tried(core, &place).await?;
        words::answers_at(place.host(), place.address)
    };
    {
        let _one = core.arena.accounts.lock().await;
        // Signed out or in anew while it was tried: this belongs to nobody any more.
        let is_there = |s: &super::State| matches!(&s.account, Seen::In(now) if Arc::ptr_eq(now, &account));
        if !is_there(&core.arena.state()) || core.arena.state().screens != screen {
            return Ok(None);
        }
        let anew = signin::Account { place, ..(*account).clone() };
        signin::write(core, &anew).await.map_err(|_| crate::words::NOT_KEPT)?;
        let mut state = core.arena.state();
        state.account = Seen::In(Arc::new(anew));
        // The clients of the old way are not used again; what is under way with them comes to its end.
        state.open = None;
        state.given.leave();
        (state.away, state.heard) = (None, false);
    }
    super::stands_anew(core);
    core.arena.turned.notify_waiters();
    look::after(core);
    Ok(Some(text))
}

/// Makes the connection to Arena's two names the way its clients would, and closes it: no request, no key and no name of
/// the person's is sent. The sentence says what is wrong, and at which of the two.
pub(super) async fn tried(core: &Arc<Core>, place: &Place) -> Result<(), String> {
    // By the clock the handshake goes by. One whose time is over vouches for nothing, and whoever answers would only
    // be called unknown.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    if place.cert().is_some_and(|c| !c.is_valid(i64::try_from(now).unwrap_or(i64::MAX))) {
        return Err(words::EXPIRED.into());
    }
    let (own, to) = (core.clone(), place.clone());
    let config = tokio::task::spawn_blocking(move || way::tls(&to.way(&own))).await;
    let config = config.ok().and_then(Result::ok).ok_or(words::UNREADABLE)?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config));
    let mut done = None;
    for url in [&place.url, &place.gateway] {
        let (host, port) = host_of(url);
        let port = port.unwrap_or(443);
        if done.replace((host, port)) == Some((host, port)) {
            continue;
        }
        let name = ServerName::try_from(host.to_string()).map_err(|_| words::NO_ADDRESS)?;
        let sock = async {
            match place.address {
                Some(a) => tokio::net::TcpStream::connect((a, port)).await,
                None => {
                    let all: Vec<_> = tokio::net::lookup_host((host, port)).await.into_iter().flatten().collect();
                    if all.is_empty() {
                        return Err(std::io::ErrorKind::NotFound.into());
                    }
                    tokio::net::TcpStream::connect(&*all).await
                }
            }
        };
        let sock = match tokio::time::timeout(SOON, sock).await {
            Ok(Ok(sock)) => sock,
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Err(words::name_leads_nowhere(host)),
            _ => return Err(words::silent_at(host, place.address, port)),
        };
        match tokio::time::timeout(SOON, tls.connect(name, sock)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                let why = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>());
                return Err(match why {
                    Some(rustls::Error::InvalidCertificate(_)) if shows_the_ca(place, url).await => {
                        words::NO_SERVER_NAME.into()
                    }
                    Some(rustls::Error::InvalidCertificate(e)) => refused(e, host, place),
                    _ => words::no_https_at(host),
                });
            }
            Err(_) => return Err(words::silent_at(host, place.address, port)),
        }
    }
    Ok(())
}

/// Whether what answers at `url` shows, as its own, the very certificate that was given as a CA: one made by hand
/// without a server's name in it, which no check takes.
async fn shows_the_ca(place: &Place, url: &str) -> bool {
    let Some(given) = place.cert().filter(|c| c.counts == Counts::Ca) else { return false };
    let shown = signin::shown_at(url, place.address).await;
    shown.is_some_and(|(shown, _)| shown[0].as_ref() == given.der.as_slice())
}

fn refused(e: &CertificateError, host: &str, place: &Place) -> String {
    match e {
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            words::certificate_of_another(host)
        }
        CertificateError::Expired
        | CertificateError::ExpiredContext { .. }
        | CertificateError::NotValidYet
        | CertificateError::NotValidYetContext { .. } => words::EXPIRED.into(),
        _ if place.ca.is_none() && place.own.is_none() => words::nobody_knows_it(host),
        _ => words::another_answers(host),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn cert(name: &str) -> Cert {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs").join(name);
        cert::given(&std::fs::read(file).unwrap()).unwrap()
    }

    fn computer() -> Place {
        Place {
            address: Some("192.168.1.20".parse().unwrap()),
            ca: Some(cert("ca.pem").pem()),
            from: Some("SHOP-PC".into()),
            ..Place::of("https://arena.invalid", Some("https://answers.arena.invalid")).unwrap()
        }
    }

    fn typed() -> Place {
        Place::of("arena.invalid", None).unwrap()
    }

    fn with(m: &Value, computer: Option<&Place>, before: Option<&Place>, chosen: Option<&Cert>) -> Place {
        let typed = typed();
        merged(computer.or(before).unwrap_or(&typed), m, computer, before, chosen).unwrap()
    }

    #[test]
    fn what_the_computer_knows_is_used_until_the_person_says_another_thing() {
        let k = computer();
        let p = with(&json!({}), Some(&k), None, None);
        assert_eq!(p, k);
        // The form sends back what stood in it: that is still the computer's.
        let p = with(&json!({"address": "192.168.1.20", "cert": cert("ca.pem").sha256()}), Some(&k), None, None);
        assert_eq!(p, k);
        let own = cert("own.pem");
        let p = with(&json!({"address": "10.0.0.5", "cert": own.sha256()}), Some(&k), None, Some(&own));
        assert_eq!((p.address, p.mine_address), (Some("10.0.0.5".parse().unwrap()), true));
        assert_eq!((&p.ca, p.own.as_ref(), p.mine_cert), (&None, Some(&own.der), true));
        assert_eq!(p.gateway, k.gateway, "the gateway is the computer's all the same");
        // Set once, it stays the person's: the computer's does not come back by itself.
        let again = with(&json!({}), Some(&k), Some(&p), None);
        assert_eq!(again, p);
        let emptied = with(&json!({"address": ""}), Some(&k), Some(&p), None);
        assert_eq!((emptied.address, emptied.mine_address), (None, true));
        assert_eq!(with(&json!({}), Some(&k), Some(&emptied), None).address, None);
    }

    #[test]
    fn a_certificate_that_was_taken_away_does_not_come_back_by_itself() {
        let k = computer();
        let p = with(&json!({"cert": "none"}), Some(&k), Some(&k), None);
        assert_eq!((&p.ca, &p.own, p.mine_cert), (&None, &None, true));
        assert_eq!(with(&json!({}), Some(&k), Some(&p), None).ca, None);
        // It is offered, by the computer's name; also while that one does not answer.
        assert_eq!(told(&p, Some(&k))["offer"], "SHOP-PC");
        assert_eq!(told(&p, None)["offer"], "SHOP-PC");
        assert_eq!((&told(&k, Some(&k))["offer"], &told(&k, Some(&k))["from"]), (&Value::Null, &json!("SHOP-PC")));
        assert_eq!(told(&p, Some(&k))["from"], "SHOP-PC", "the address is still its");
        let own = with(&json!({"cert": cert("own.pem").sha256()}), Some(&k), None, Some(&cert("own.pem")));
        assert_eq!(told(&own, Some(&k))["from"], Value::Null, "the certificate is not");
        // The person's own address beside the computer's certificate: the certificate is still said to be the computer's.
        let mixed = with(&json!({"address": "10.0.0.5"}), Some(&k), None, None);
        let m = told(&mixed, Some(&k));
        assert_eq!((&m["from"], &m["cert"]["from"]), (&Value::Null, &json!("SHOP-PC")));
        assert_eq!(told(&k, Some(&k))["cert"]["from"], "SHOP-PC");
        assert_eq!(told(&own, Some(&k))["cert"]["from"], Value::Null);
        let back = with(&json!({"cert": "theirs"}), Some(&k), Some(&p), None);
        assert_eq!((back.ca, back.mine_cert), (k.ca.clone(), false));
        let silent = merged(&p, &json!({"cert": "theirs"}), None, Some(&p), None);
        assert_eq!(silent, Err(words::computer_silent(Some("SHOP-PC"))));
    }

    /// What a computer says is its CA is held as a person's file is: of several the one on top, which is the one that is
    /// shown; and one that is no CA counts as the server's own.
    #[test]
    fn of_what_a_computer_calls_its_ca_the_one_that_is_shown_counts() {
        let file = |name: &str| {
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs").join(name);
            std::fs::read_to_string(file).unwrap()
        };
        let said = |names: &[&str]| {
            let ca: String = names.iter().map(|n| file(n)).collect();
            said_by_computer(&json!({"type": "phone_arena", "url": "https://arena.invalid", "ca": ca})).unwrap()
        };
        let one = said(&["ca.pem"]);
        assert_eq!((one.ca, one.own), (Some(cert("ca.pem").pem()), None));
        // A whole chain: the one on top, in whichever order.
        for chain in [["deep-middle.pem", "deep-ca.pem"], ["deep-ca.pem", "deep-middle.pem"]] {
            let p = said(&chain);
            assert_eq!((p.cert(), p.ca, p.own), (Some(cert("deep-ca.pem")), Some(cert("deep-ca.pem").pem()), None));
        }
        // Two that do not belong together: the second would count and never be shown.
        let two = said(&["ca.pem", "other-ca.pem"]);
        assert_eq!((two.cert(), two.ca, two.own), (None, None, None));
        // Arena's own certificate, which may vouch for nothing.
        let leaf = said(&["arena.pem"]);
        assert_eq!(leaf.cert().map(|c| c.counts), Some(Counts::Own));
        assert_eq!((&leaf.ca, leaf.own.as_ref()), (&None, Some(&cert("arena.pem").der)));
        // A CA with a name of its own is a CA: the computer uses it as one.
        let named = said(&["named-ca.pem"]);
        assert_eq!((named.cert().map(|c| c.counts), named.own), (Some(Counts::Ca), None));
        assert!(!named.mine_cert && !leaf.mine_cert);
    }

    #[test]
    fn without_the_computer_what_was_used_goes_on() {
        let before = with(&json!({}), Some(&computer()), None, None);
        let p = with(&json!({"address": "192.168.1.20"}), None, Some(&before), None);
        assert_eq!(p, before);
        // A yes to a certificate is the person's own.
        let mut yes = typed();
        yes.trusts(&cert("other-ca.pem"));
        assert_eq!(with(&json!({}), Some(&computer()), Some(&yes), None).cert(), Some(cert("other-ca.pem")));
        let wrong = json!({"cert": cert("own.pem").sha256()});
        assert_eq!(merged(&typed(), &wrong, None, None, None), Err(words::ADD_IT_AGAIN.into()));
        let wrong = json!({"address": "my computer"});
        assert_eq!(merged(&typed(), &wrong, None, None, None), Err(words::BAD_NETWORK_ADDRESS.into()));
    }

    #[test]
    fn the_two_names_are_told_for_what_is_written() {
        let mut given = Given::default();
        let m = place_told(&given, "https://arena.home:8443/");
        assert_eq!((&m["name"], &m["gateway"]), (&json!("arena.home"), &json!("gateway.arena.home")));
        assert_eq!((&m["text"], &m["cert"]), (&Value::Null, &Value::Null));
        for (url, number) in [
            ("192.168.1.20", "192.168.1.20"),
            ("https://192.168.1.20:8443", "192.168.1.20"),
            ("https://[fd00::5]:8443/", "fd00::5"),
            (" fd00::5 ", "fd00::5"),
        ] {
            let m = place_told(&given, url);
            assert_eq!((&m["number"], &m["name"]), (&json!(number), &Value::Null), "{url}");
        }
        assert_eq!(place_told(&given, "https://192.168.1.20")["text"], words::NO_NAME);
        assert_eq!(place_told(&given, "http://arena.home")["text"], words::PLAIN);
        assert_eq!(place_told(&given, "")["text"], words::NO_ADDRESS);
        // The computer knows a gateway of another name; at another port it is another Arena.
        given.computer = Some(computer());
        given.chosen = Some(cert("own.pem"));
        let m = place_told(&given, "arena.invalid");
        assert_eq!(m["gateway"], "answers.arena.invalid");
        assert_eq!(m["cert"], words::not_for_answers("answers.arena.invalid"));
        assert_eq!(place_told(&given, "arena.invalid:8443")["gateway"], "gateway.arena.invalid");
    }

    #[test]
    fn a_certificate_is_told_with_its_number_and_what_it_is_for() {
        let now = 1_798_000_000_000;
        let place = typed();
        let own = cert("own-default.pem");
        let m = cert_told(&own, Some(&place), now);
        assert_eq!((&m["state"], &m["kind"], &m["sha256"]), (&json!("look"), &json!("own"), &json!(own.sha256())));
        assert_eq!(m["names"], json!(["arena.invalid", "gateway.arena.invalid"]));
        assert_eq!(m["text"], words::counts_for("arena.invalid", "gateway.arena.invalid"));
        assert_eq!(STANDARD.decode(m["der"].as_str().unwrap()).unwrap(), own.der);
        let m = cert_told(&own, Some(&Place::of("arena.home", None).unwrap()), now);
        assert_eq!((&m["names"], &m["state"]), (&json!([]), &json!("look")));
        assert_eq!(m["text"], words::for_neither("arena.home", "gateway.arena.home"));
        // With no address yet nobody can say what it is for.
        let m = cert_told(&own, None, now);
        assert_eq!((&m["names"], &m["text"]), (&Value::Null, &Value::Null));
        assert_eq!(cert_told(&cert("ca.pem"), Some(&place), now)["kind"], "ca");
        // A CA that may be meant as the server's own: said as a warning, which the shell draws for fewer than two names.
        let m = cert_told(&cert("own-bare.pem"), Some(&place), now);
        assert_eq!((&m["kind"], &m["names"], &m["state"]), (&json!("ca"), &json!([]), &json!("look")));
        assert_eq!(m["text"], words::names_no_server("arena.invalid", "gateway.arena.invalid"));
        let m = cert_told(&cert("own-expired.pem"), Some(&place), now);
        assert_eq!((&m["state"], &m["text"]), (&json!("not_valid"), &json!(words::NOT_VALID_TODAY)));
    }
}
