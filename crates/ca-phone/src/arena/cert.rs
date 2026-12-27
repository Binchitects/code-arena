//! The certificate of an Arena in somebody's own network: a file or a pasted text read, the one in it that counts, and
//! what of it is shown before it does.
//!
//! What comes in may hold a private key by mistake. So it is looked for that first; it is refused then, and the bytes
//! are overwritten like a password's. Of the rest nothing is kept but the one certificate.

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ca_net::own::{self, Read};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use sha2::Digest as _;

use super::{Place, host_of};
use crate::Zeroizing;
use crate::words::arena as words;

/// The most that is read: a certificate has a few KB, a whole chain some more.
pub const MOST: usize = 64 * 1024;

/// How a certificate counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    /// A CA: it vouches for others.
    Ca,
    /// A server's own: exactly this one.
    Own,
}

impl Counts {
    pub fn word(self) -> &'static str {
        match self {
            Counts::Ca => "ca",
            Counts::Own => "own",
        }
    }
}

/// One certificate, and what is read of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cert {
    pub der: Vec<u8>,
    pub counts: Counts,
    read: Read,
}

/// Why nothing of what was given is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoCert {
    Key,
    Nothing,
    Several,
    TooLarge,
}

impl NoCert {
    pub fn text(self) -> &'static str {
        match self {
            NoCert::Key => words::HOLDS_A_KEY,
            NoCert::Nothing => words::NO_CERTIFICATE,
            NoCert::Several => words::SEVERAL_CERTIFICATES,
            NoCert::TooLarge => words::CERTIFICATE_TOO_LARGE,
        }
    }
}

impl Cert {
    pub fn of(der: &[u8]) -> Option<Cert> {
        let read = own::read(der)?;
        // As openssl makes a server's own certificate it is marked as a CA too. A CA is for no server.
        let counts = if read.ca && !read.named { Counts::Ca } else { Counts::Own };
        Some(Cert { der: der.to_vec(), counts, read })
    }

    /// It is known to vouch for another: a CA, whatever names of its own it carries.
    pub fn as_ca(mut self) -> Cert {
        self.counts = Counts::Ca;
        self
    }

    /// It is marked as one that may vouch for others.
    pub fn is_marked_ca(&self) -> bool {
        self.read.ca
    }

    /// Its number, as `openssl x509 -fingerprint -sha256` has it but for the colons.
    pub fn sha256(&self) -> String {
        super::signin::hex(&sha2::Sha256::digest(&self.der))
    }

    /// The name it gives itself, for a line. Signs without a face are left out.
    pub fn name(&self) -> Option<String> {
        let name: String = self.read.name()?.chars().filter(|c| !c.is_control()).collect();
        (!name.trim().is_empty()).then(|| name.trim().to_string())
    }

    /// The last moment it is good, in milliseconds.
    pub fn until(&self) -> i64 {
        self.read.until.saturating_mul(1000)
    }

    /// Whether it is good at that time (milliseconds).
    pub fn is_valid(&self, now: i64) -> bool {
        (self.read.from..=self.read.until).contains(&now.div_euclid(1000))
    }

    /// Which of an Arena's two names it is for.
    pub fn names<'a>(&self, place: &'a Place) -> Vec<&'a str> {
        let der = CertificateDer::from(self.der.as_slice());
        let is_for =
            |host: &&str| ServerName::try_from(host.to_string()).is_ok_and(|name| own::is_for(&der, &name).is_ok());
        place.hosts().into_iter().filter(is_for).collect()
    }

    /// Why a server's own certificate would be refused at that Arena. None for a CA, which has no names: but for one
    /// that looks like a server's own made without them.
    pub fn is_not_for(&self, place: &Place) -> Option<String> {
        let all = place.hosts();
        if self.counts == Counts::Ca {
            // Made by itself and called as Arena is: most likely meant as the server's own, which it cannot be.
            let called = self.name().filter(|_| self.read.is_by_itself());
            let as_arena = called.is_some_and(|n| all.iter().any(|host| host.eq_ignore_ascii_case(&n)));
            return as_arena.then(|| words::names_no_server(all[0], all[1]));
        }
        let has = self.names(place);
        match has.as_slice() {
            [] => Some(words::for_neither(all[0], all[1])),
            [one] if all[0] != all[1] => {
                Some(if *one == all[0] { words::not_for_answers(all[1]) } else { words::not_for_name(all[0]) })
            }
            _ => None,
        }
    }

    pub fn pem(&self) -> Vec<u8> {
        super::signin::pem_of(&self.der)
    }
}

/// The first certificate of a file that was kept: the one that is shown for it.
pub fn first(pem: &[u8]) -> Option<Cert> {
    let (certs, _) = sections(pem);
    certs.iter().find_map(|der| Cert::of(der))
}

/// The one certificate that counts in what a person gave, or why there is none.
pub fn given(bytes: &[u8]) -> Result<Cert, NoCert> {
    if bytes.len() > MOST {
        return Err(NoCert::TooLarge);
    }
    if names_a_key(bytes) || is_key(bytes) {
        return Err(NoCert::Key);
    }
    let mut certs = Vec::new();
    if let Some(one) = Cert::of(bytes) {
        certs.push(one);
    } else {
        let (found, key) = sections(bytes);
        if key {
            return Err(NoCert::Key);
        }
        for cert in found.iter().filter_map(|der| Cert::of(der)) {
            if !certs.contains(&cert) {
                certs.push(cert);
            }
        }
    }
    the_one(certs)
}

/// The one certificate that counts of what a paired computer calls the CA of its Arena, read as a person's file is: of
/// a whole chain the one on top, and none of several that do not belong together, as only one is ever shown. One that
/// is marked as a CA is one, whatever names it carries, as the computer uses it so. One that is not counts as the
/// server's own: it vouches for nothing.
pub fn brought(pem: &[u8]) -> Option<Cert> {
    if pem.len() > MOST {
        return None;
    }
    let mut certs = Vec::new();
    for cert in sections(pem).0.iter().filter_map(|der| Cert::of(der)) {
        if !certs.contains(&cert) {
            certs.push(cert);
        }
    }
    let one = the_one(certs).ok()?;
    Some(if one.read.ca { one.as_ca() } else { one })
}

/// With several, the CA or the self-signed one; with several of these, the one the others come from.
fn the_one(mut certs: Vec<Cert>) -> Result<Cert, NoCert> {
    if certs.len() > 1 {
        let on_top: Vec<usize> = (0..certs.len()).filter(|i| certs[*i].read.is_by_itself()).collect();
        let meant = match on_top.as_slice() {
            [top] => certs.iter().all(|c| comes_from(c, &certs[*top], &certs)).then_some(*top),
            [] => {
                let mut cas = (0..certs.len()).filter(|i| certs[*i].read.ca);
                cas.next().filter(|_| cas.next().is_none())
            }
            _ => None,
        };
        return meant.map(|i| certs.swap_remove(i)).ok_or(NoCert::Several);
    }
    certs.pop().ok_or(NoCert::Nothing)
}

/// Whether `cert` says, over those between, that it was made by `top`.
fn comes_from(cert: &Cert, top: &Cert, all: &[Cert]) -> bool {
    let mut at = cert;
    for _ in 0..=all.len() {
        if at == top {
            return true;
        }
        match all.iter().find(|c| *c != at && c.read.subject == at.read.issuer) {
            Some(above) => at = above,
            None => return false,
        }
    }
    false
}

/// A line that names a private key, in whatever way it is written: `BEGIN RSA PRIVATE KEY`, `ENCRYPTED PRIVATE KEY`,
/// PuTTY's and OpenSSH's own, and also one saved with two bytes a sign.
fn names_a_key(bytes: &[u8]) -> bool {
    const WORDS: &[u8] = b"PRIVATEKEY";
    const PUTTY: &[u8] = b"PRIVATE-LINES";
    let letters: Zeroizing<Vec<u8>> = Zeroizing::new(
        bytes.iter().filter(|b| **b != 0 && !b.is_ascii_whitespace()).map(u8::to_ascii_uppercase).collect(),
    );
    [WORDS, PUTTY].iter().any(|w| letters.windows(w.len()).any(|l| l == *w))
}

/// The bytes of a key without a word about it: PKCS#8, PKCS#1, SEC1, a `.p12` with the certificate and its key, and a
/// PKCS#8 that is closed with a password.
fn is_key(der: &[u8]) -> bool {
    PrivateKeyDer::try_from(der).is_ok() || own::is_closed_key(der)
}

/// The certificates in a text, each between its two lines; or, with those lines left out, the one the text is. And
/// whether one of the pieces is a private key.
fn sections(text: &[u8]) -> (Vec<Zeroizing<Vec<u8>>>, bool) {
    const BEGIN: &[u8] = b"-----BEGIN ";
    let (mut certs, mut key, mut any) = (Vec::new(), false, false);
    let mut rest = text;
    while let Some(at) = find(rest, BEGIN) {
        any = true;
        rest = &rest[at + BEGIN.len()..];
        let Some(end) = find(rest, b"-----") else { break };
        let label = &rest[..end];
        rest = &rest[end + 5..];
        let body = &rest[..find(rest, b"-----").unwrap_or(rest.len())];
        let Some(der) = decoded(body) else { continue };
        key |= is_key(&der);
        if matches!(label, b"CERTIFICATE" | b"X509 CERTIFICATE" | b"TRUSTED CERTIFICATE") {
            certs.push(der);
        }
    }
    if !any {
        // The first line was not copied, or neither.
        let body = &text[..find(text, b"-----").unwrap_or(text.len())];
        if let Some(der) = decoded(body) {
            key |= is_key(&der);
            certs.push(der);
        }
    }
    (certs, key)
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    text.windows(what.len()).position(|w| w == what)
}

/// Base64 with whatever blanks and line ends it was pasted with, and with its `=` or without.
fn decoded(body: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    const LOOSE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let signs: Zeroizing<Vec<u8>> = Zeroizing::new(body.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect());
    let der = Zeroizing::new(LOOSE.decode(&*signs).ok()?);
    (!der.is_empty()).then_some(der)
}

impl Place {
    /// Arena's name and its gateway's.
    pub fn hosts(&self) -> [&str; 2] {
        [host_of(&self.url).0, host_of(&self.gateway).0]
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn file(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs").join(name))
            .unwrap()
    }

    fn der(name: &str) -> Vec<u8> {
        given(&file(name)).unwrap().der
    }

    fn arena() -> Place {
        Place::of("arena.invalid", None).unwrap()
    }

    #[test]
    fn a_certificate_is_read_in_every_way_a_person_has_it() {
        let whole = file("ca.pem");
        let bytes = der("ca.pem");
        let text = String::from_utf8(whole.clone()).unwrap();
        let without: String = text.lines().filter(|l| !l.starts_with('-')).collect::<Vec<_>>().join("\n");
        let ways: Vec<Vec<u8>> = vec![
            whole,
            bytes.clone(),
            text.replace('\n', "\r\n").into(),
            // As a chat program or a form makes one line of it.
            text.replace('\n', " ").into(),
            format!("\u{feff}Here it is:\n\n{text}\nBye").into(),
            without.clone().into(),
            format!("{without}\n-----END CERTIFICATE-----\n").into(),
            text.trim_end().trim_end_matches("-----END CERTIFICATE-----").as_bytes().to_vec(),
            text.replace(" CERTIFICATE", " X509 CERTIFICATE").into(),
            format!("{text}{text}").into(),
        ];
        for way in ways {
            let cert = given(&way).unwrap_or_else(|e| panic!("{e:?}: {}", String::from_utf8_lossy(&way)));
            assert_eq!((cert.counts, &cert.der), (Counts::Ca, &bytes));
        }
    }

    #[test]
    fn a_private_key_is_refused_however_it_comes() {
        let pem = file("own.key");
        let text = String::from_utf8(pem.clone()).unwrap();
        let body: String = text.lines().filter(|l| !l.starts_with('-')).collect();
        let bytes = decoded(body.as_bytes()).unwrap().to_vec();
        let mut both = file("own.pem");
        both.extend(&pem);
        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        // SEQUENCE { SEQUENCE { OBJECT … }, OCTETS }, and the beginning of a .p12.
        let closed = vec![0x30, 9, 0x30, 4, 6, 2, 0x2a, 3, 4, 1, 7];
        let p12 = vec![0x30, 9, 2, 1, 3, 0x30, 4, 6, 2, 0x2a, 3];
        let relabelled = text.replace("PRIVATE KEY", "CERTIFICATE");
        for (i, way) in
            [pem, bytes, body.into_bytes(), both, wide, closed, p12, relabelled.into_bytes()].into_iter().enumerate()
        {
            assert_eq!(given(&way), Err(NoCert::Key), "{i}");
        }
        for words in ["-----BEGIN OPENSSH PRIVATE KEY-----", "Private-Lines: 14", "-----BEGIN ENCRYPTED PRIVATE KEY"] {
            assert_eq!(given(words.as_bytes()), Err(NoCert::Key));
        }
    }

    #[test]
    fn what_is_no_certificate_or_too_much_is_refused() {
        let request = b"-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----\n";
        for not in
            [&b""[..], b"hello", b"-----BEGIN CERTIFICATE-----\n!!\n-----END CERTIFICATE-----", request, &[0x30, 0]]
        {
            assert_eq!(given(not), Err(NoCert::Nothing), "{}", String::from_utf8_lossy(not));
        }
        let mut long = file("ca.pem");
        long.resize(MOST + 1, b' ');
        assert_eq!(given(&long), Err(NoCert::TooLarge));
        long.pop();
        assert!(given(&long).is_ok());
    }

    #[test]
    fn of_several_the_one_on_top_counts() {
        let all = |names: &[&str]| names.iter().flat_map(|n| file(n)).collect::<Vec<u8>>();
        for (names, is) in [
            (&["arena.pem", "ca.pem"][..], "ca.pem"),
            (&["ca.pem", "arena.pem"], "ca.pem"),
            (&["deep-middle.pem", "deep-ca.pem"], "deep-ca.pem"),
            // The top one is not there: one is a CA all the same.
            (&["deep-middle.pem", "arena.pem"], "deep-middle.pem"),
        ] {
            assert_eq!(given(&all(names)).unwrap().der, der(is), "{names:?}");
        }
        for names in [
            &["ca.pem", "other-ca.pem"][..],
            &["own.pem", "own-other.pem"],
            // One on top, and one that is not of its making.
            &["ca.pem", "other-ca-arena.pem"],
            &["arena.pem", "other-ca-arena.pem"],
        ] {
            assert_eq!(given(&all(names)), Err(NoCert::Several), "{names:?}");
        }
    }

    /// A part of a certificate: its kind, its length, its bytes.
    fn part(tag: u8, inside: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match inside.len() {
            n @ 0..=0x7f => out.push(n as u8),
            n @ 0x80..=0xff => out.extend([0x81, n as u8]),
            n => out.extend([0x82, (n >> 8) as u8, n as u8]),
        }
        out.extend(inside);
        out
    }

    /// The smallest thing that is laid out as a certificate: number `subject`, made by number `issuer`.
    fn tiny(subject: u16, issuer: u16) -> Vec<u8> {
        let name = |n: u16| part(0x30, &part(2, &n.to_be_bytes()));
        let time = part(0x17, b"260101000000Z");
        let inner = [part(2, &[1]), part(0x30, &[]), name(issuer), part(0x30, &[time.clone(), time].concat())];
        let inner = [inner.concat(), name(subject), part(0x30, &[])].concat();
        part(0x30, &[part(0x30, &inner), part(0x30, &[]), part(3, &[])].concat())
    }

    /// As many certificates as 64 KB hold, each made by the one before it: the longest way there is from each to the
    /// one on top. It is read in a moment, on the thread everything else waits for.
    #[test]
    fn a_file_full_of_certificates_is_read_in_a_moment() {
        assert!(Cert::of(&tiny(1, 0)).is_some_and(|c| !c.read.is_by_itself()));
        let mut file = Vec::new();
        let mut so_many = 0u16;
        loop {
            let next = pem_of(&tiny(so_many, so_many.saturating_sub(1)));
            if file.len() + next.len() > MOST {
                break;
            }
            // The one on top last: whichever is looked at first is furthest from it.
            file.splice(0..0, next);
            so_many += 1;
        }
        assert!(so_many > 300, "{so_many}");
        let began = std::time::Instant::now();
        assert_eq!(given(&file).map(|c| c.der), Ok(tiny(0, 0)));
        let took = began.elapsed();
        assert!(took < std::time::Duration::from_secs(3), "{so_many} certificates took {took:?}");
    }

    fn pem_of(der: &[u8]) -> Vec<u8> {
        crate::arena::signin::pem_of(der)
    }

    #[test]
    fn a_self_signed_one_counts_as_itself_though_it_is_marked_as_a_ca() {
        for (name, counts) in [
            ("own.pem", Counts::Own),
            ("own-default.pem", Counts::Own),
            ("arena.pem", Counts::Own),
            ("ca.pem", Counts::Ca),
            ("deep-middle.pem", Counts::Ca),
        ] {
            assert_eq!(given(&file(name)).unwrap().counts, counts, "{name}");
        }
    }

    #[test]
    fn it_says_which_of_the_two_names_it_is_for_and_when() {
        let place = arena();
        let cert = |n: &str| given(&file(n)).unwrap();
        assert_eq!(cert("own.pem").names(&place), ["arena.invalid", "gateway.arena.invalid"]);
        assert_eq!(cert("own.pem").is_not_for(&place), None);
        assert_eq!(cert("ca.pem").is_not_for(&place), None);
        let one = cert("own-one-name.pem");
        assert_eq!(one.names(&place), ["arena.invalid"]);
        assert_eq!(one.is_not_for(&place), Some(words::not_for_answers("gateway.arena.invalid")));
        let none = cert("own.pem").is_not_for(&Place::of("llm.example", None).unwrap());
        assert_eq!(none, Some(words::for_neither("llm.example", "gateway.llm.example")));
        let other = Place { gateway: "https://arena.invalid".into(), ..Place::of("llm.example", None).unwrap() };
        assert_eq!(one.is_not_for(&other), Some(words::not_for_name("llm.example")));

        let now = 1_798_000_000_000;
        assert!(cert("own.pem").is_valid(now));
        assert!(!cert("own-expired.pem").is_valid(now) && !cert("own-early.pem").is_valid(now));
        assert_eq!(cert("own-expired.pem").until(), 1_609_459_200_000);
        assert_eq!(cert("own.pem").name().as_deref(), Some("arena.invalid"));
        assert_eq!(first(&cert("own.pem").pem()), Some(cert("own.pem")));
    }

    /// As `openssl req -x509` makes one when it is told a name and nothing else: nobody can tell it from a CA, and no
    /// program takes it as a server's own.
    #[test]
    fn one_called_as_arena_with_no_name_of_a_server_in_it_is_warned_of() {
        let bare = given(&file("own-bare.pem")).unwrap();
        assert_eq!((bare.counts, bare.names(&arena())), (Counts::Ca, vec![]));
        let warned = words::names_no_server("arena.invalid", "gateway.arena.invalid");
        assert_eq!(bare.is_not_for(&arena()), Some(warned));
        // For an Arena of another name it may well be the CA that made its certificate.
        assert_eq!(bare.is_not_for(&Place::of("llm.example", None).unwrap()), None);
        // One under another CA is no server's own made by hand.
        assert_eq!(given(&file("deep-middle.pem")).unwrap().is_not_for(&arena()), None);
    }
}
