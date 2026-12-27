//! A server's own certificate that a person gave for it (an Arena at home signs its own): it counts as exactly that
//! certificate, and is never a root that others are trusted by.
//!
//! The usual check refuses such a one when it is marked as a CA too, which is how openssl makes them unless it is told
//! otherwise. So what answers is held against the bytes that were given, and then for itself: the names in it, its two
//! dates, and with each handshake that the server holds its key. Whatever else answers goes the usual way.
//!
//! The dates are read here by hand ([`read`]), as no library this program has gives them: it walks from one part of the
//! certificate to the next, and refuses a shape it does not know.

use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, Error, SignatureScheme};

/// What is read of a certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    /// Who made it and whose it is, as they are written in it.
    pub issuer: Vec<u8>,
    pub subject: Vec<u8>,
    /// From when until when it is good, both with them: seconds since 1970.
    pub from: i64,
    pub until: i64,
    /// It is marked as one that may vouch for others.
    pub ca: bool,
    /// It holds the name or the number of a server: what a server's has and a CA's has not.
    pub named: bool,
}

impl Read {
    /// Whether it says of itself that it was made by whom it is for. Nothing is checked by it.
    pub fn is_by_itself(&self) -> bool {
        self.issuer == self.subject
    }

    /// The name it gives itself: the last common name in it, else its organisation. Whoever made it chose that, and what
    /// is in it is shown as it is: signs nobody sees too.
    pub fn name(&self) -> Option<String> {
        name_in(&self.subject)
    }
}

/// Whether a certificate is good for `name` at that time, by its own names and dates alone: not who made it.
pub fn holds(cert: &CertificateDer<'_>, name: &ServerName<'_>, now: UnixTime) -> Result<(), Error> {
    let read = read(cert).ok_or(CertificateError::BadEncoding)?;
    let now = i64::try_from(now.as_secs()).map_err(|_| CertificateError::BadEncoding)?;
    if now < read.from {
        return Err(CertificateError::NotValidYet.into());
    }
    if now > read.until {
        return Err(CertificateError::Expired.into());
    }
    is_for(cert, name)
}

/// Whether `name` is among the names of a certificate.
pub fn is_for(cert: &CertificateDer<'_>, name: &ServerName<'_>) -> Result<(), Error> {
    rustls::client::verify_server_name(&ParsedCertificate::try_from(cert)?, name)
}

/// Trusts one certificate as it is, and beside it what the usual check does.
#[derive(Debug)]
pub(crate) struct Exactly {
    own: CertificateDer<'static>,
    /// None: this system has no root at all.
    others: Option<Arc<WebPkiServerVerifier>>,
    crypto: Arc<CryptoProvider>,
}

impl Exactly {
    pub fn new(own: Vec<u8>, others: Option<Arc<WebPkiServerVerifier>>, crypto: Arc<CryptoProvider>) -> Exactly {
        Exactly { own: own.into(), others, crypto }
    }
}

impl ServerCertVerifier for Exactly {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        between: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if end.as_ref() == self.own.as_ref() {
            return holds(end, name, now).map(|()| ServerCertVerified::assertion());
        }
        match &self.others {
            Some(others) => others.verify_server_cert(end, between, name, ocsp, now),
            None => Err(CertificateError::UnknownIssuer.into()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        end: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(message, end, signed, &self.crypto.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        end: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(message, end, signed, &self.crypto.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto.signature_verification_algorithms.supported_schemes()
    }
}

// ---- a certificate taken apart ----

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;
const BOOLEAN: u8 = 0x01;
const OBJECT: u8 = 0x06;
const OCTETS: u8 = 0x04;
const BITS: u8 = 0x03;
const UTC_TIME: u8 = 0x17;
const TIME: u8 = 0x18;
const VERSION: u8 = 0xa0;
const EXTENSIONS: u8 = 0xa3;
/// The objects 2.5.29.19 (basicConstraints) and 2.5.29.17 (subjectAltName).
const CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13];
const NAMES: &[u8] = &[0x55, 0x1d, 0x11];
/// 2.5.4.3 (commonName) and 2.5.4.10 (organizationName).
const COMMON: &[u8] = &[0x55, 4, 3];
const ORGANISATION: &[u8] = &[0x55, 4, 10];
/// In subjectAltName: a DNS name, an IP address.
const HOST: u8 = 0x82;
const NUMBER: u8 = 0x87;

/// The parts of a certificate in their order; none for anything that is not laid out as one, byte for byte.
pub fn read(der: &[u8]) -> Option<Read> {
    let mut whole = Parts(der);
    let mut outer = Parts(whole.of(SEQUENCE)?);
    let mut cert = Parts(outer.of(SEQUENCE)?);
    // How it is signed, and the signature: nothing comes after them.
    outer.of(SEQUENCE)?;
    outer.of(BITS)?;
    (outer.is_empty() && whole.is_empty()).then_some(())?;

    cert.maybe(VERSION)?;
    cert.of(INTEGER)?;
    cert.of(SEQUENCE)?;
    let issuer = cert.of(SEQUENCE)?.to_vec();
    let mut dates = Parts(cert.of(SEQUENCE)?);
    let (from, until) = (dates.time()?, dates.time()?);
    (dates.is_empty() && from <= until).then_some(())?;
    let subject = cert.of(SEQUENCE)?.to_vec();
    // Its key, and two marks nobody uses any more.
    cert.of(SEQUENCE)?;
    cert.maybe(0x81)?;
    cert.maybe(0x82)?;
    let (mut ca, mut names) = (None, None);
    if let Some(all) = cert.maybe(EXTENSIONS)? {
        let mut all = Parts(all);
        let mut each = Parts(all.of(SEQUENCE)?);
        all.is_empty().then_some(())?;
        while !each.is_empty() {
            let mut one = Parts(each.of(SEQUENCE)?);
            let what = one.of(OBJECT)?;
            one.maybe(BOOLEAN)?;
            let value = one.of(OCTETS)?;
            one.is_empty().then_some(())?;
            // Said twice, one of the two would not be looked at.
            if what == CONSTRAINTS && ca.replace(constraints(value)?).is_some() {
                return None;
            }
            if what == NAMES && names.replace(hosts(value)?).is_some() {
                return None;
            }
        }
    }
    cert.is_empty().then_some(())?;
    Some(Read { issuer, subject, from, until, ca: ca.unwrap_or(false), named: names.unwrap_or(false) })
}

/// Whether this is a private key closed with a password (PKCS#8): how it was closed, and then nothing but its bytes.
pub fn is_closed_key(der: &[u8]) -> bool {
    let inside = |der| {
        let mut whole = Parts(der);
        let mut both = Parts(whole.of(SEQUENCE)?);
        Parts(both.of(SEQUENCE)?).of(OBJECT)?;
        both.of(OCTETS)?;
        both.is_empty().then_some(())
    };
    inside(der).is_some()
}

fn constraints(value: &[u8]) -> Option<bool> {
    let mut whole = Parts(value);
    let mut inside = Parts(whole.of(SEQUENCE)?);
    whole.is_empty().then_some(())?;
    match inside.maybe(BOOLEAN)? {
        None => Some(false),
        Some([0xff]) => Some(true),
        Some(_) => None,
    }
}

/// Whether one of the names in it is a server's.
fn hosts(value: &[u8]) -> Option<bool> {
    let mut whole = Parts(value);
    let mut each = Parts(whole.of(SEQUENCE)?);
    whole.is_empty().then_some(())?;
    let mut any = false;
    while let Some(&tag) = each.0.first() {
        each.of(tag)?;
        any |= tag == HOST || tag == NUMBER;
    }
    Some(any)
}

fn name_in(subject: &[u8]) -> Option<String> {
    let (mut common, mut organisation) = (None, None);
    let mut sets = Parts(subject);
    while !sets.is_empty() {
        let mut set = Parts(sets.of(0x31)?);
        while !set.is_empty() {
            let mut one = Parts(set.of(SEQUENCE)?);
            let what = one.of(OBJECT)?;
            let tag = *one.0.first()?;
            let text = one.of(tag)?;
            let text = match tag {
                // BMPString: two bytes a sign.
                0x1e => {
                    let units: Vec<u16> = text.as_chunks::<2>().0.iter().map(|b| u16::from_be_bytes(*b)).collect();
                    String::from_utf16_lossy(&units)
                }
                _ => String::from_utf8_lossy(text).into_owned(),
            };
            let to = if what == COMMON { &mut common } else { &mut organisation };
            if (what == COMMON || what == ORGANISATION) && !text.is_empty() {
                *to = Some(text);
            }
        }
    }
    common.or(organisation)
}

/// What is left of a row of parts, each a tag, its length and so many bytes.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The next part, which must be of this kind.
    fn of(&mut self, tag: u8) -> Option<&'a [u8]> {
        let (&first, rest) = self.0.split_first()?;
        (first == tag).then_some(())?;
        let (&short, rest) = rest.split_first()?;
        let (length, rest) = match short {
            0..=0x7f => (usize::from(short), rest),
            // The length is in the next bytes, as few as will do.
            0x81..=0x83 => {
                let (bytes, rest) = rest.split_at_checked(usize::from(short - 0x80))?;
                let length = bytes.iter().fold(0, |all, b| all << 8 | usize::from(*b));
                (bytes[0] != 0 && length > 0x7f).then_some((length, rest))?
            }
            _ => return None,
        };
        let (value, rest) = rest.split_at_checked(length)?;
        self.0 = rest;
        Some(value)
    }

    /// The next part if it is of this kind; else none, and it is still the next. The outer none: it is spoilt.
    fn maybe(&mut self, tag: u8) -> Option<Option<&'a [u8]>> {
        if self.0.first() == Some(&tag) { self.of(tag).map(Some) } else { Some(None) }
    }

    /// A time, in one of the two ways a certificate has: `YYMMDDHHMMSSZ` or `YYYYMMDDHHMMSSZ`.
    fn time(&mut self) -> Option<i64> {
        let long = self.0.first() == Some(&TIME);
        let text = self.of(if long { TIME } else { UTC_TIME })?;
        let digits = text.strip_suffix(b"Z")?;
        (digits.len() == if long { 14 } else { 12 } && digits.iter().all(u8::is_ascii_digit)).then_some(())?;
        let mut two = digits.chunks(2).map(|d| i64::from(d[0] - b'0') * 10 + i64::from(d[1] - b'0'));
        let mut next = || two.next();
        let year = if long {
            next()? * 100 + next()?
        } else {
            let year = next()?;
            if year < 50 { 2000 + year } else { 1900 + year }
        };
        let (month, day, hour, minute, second) = (next()?, next()?, next()?, next()?, next()?);
        ((1..=12).contains(&month) && (1..=days_in(year, month)).contains(&day)).then_some(())?;
        (hour < 24 && minute < 60 && second < 60).then_some(())?;
        Some(((days(year, month, day) * 24 + hour) * 60 + minute) * 60 + second)
    }
}

fn days_in(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1 January 1970 to a day, counted in years that begin in March so that a leap day is their last.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let of_years = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    of_years + (153 * month + 2) / 5 + day - 1 - 719_468
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rustls::pki_types::pem::PemObject;

    use super::*;

    fn cert(name: &str) -> CertificateDer<'static> {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/certs").join(name);
        CertificateDer::from_pem_file(file).unwrap()
    }

    /// Seconds since 1970, as `date -u +%s` gives them.
    const Y2020: i64 = 1_577_836_800;
    const Y2021: i64 = 1_609_459_200;
    const Y2120: i64 = 4_733_510_400;

    #[test]
    fn what_a_certificate_says_of_itself_is_read() {
        let r = read(&cert("own-expired.pem")).unwrap();
        assert_eq!((r.from, r.until), (Y2020, Y2021));
        assert!(!r.ca && r.named && r.is_by_itself());
        // Beyond 2049 a date is written in the longer way.
        assert_eq!(read(&cert("own-early.pem")).unwrap().from, Y2120);
        let r = read(&cert("own-default.pem")).unwrap();
        assert!(r.ca && r.named && r.is_by_itself());
        let r = read(&cert("ca.pem")).unwrap();
        assert!(r.ca && !r.named && r.is_by_itself());
        let r = read(&cert("arena.pem")).unwrap();
        assert!(!r.ca && r.named && !r.is_by_itself());
        assert_eq!(r.issuer, read(&cert("ca.pem")).unwrap().subject);
        assert_eq!(r.name().as_deref(), Some("Code Arena tests"));
        assert_eq!(read(&cert("own.pem")).unwrap().name().as_deref(), Some("arena.invalid"));
        assert_eq!(read(&cert("ca.pem")).unwrap().name().as_deref(), Some("Code Arena tests: a CA of its own"));
    }

    #[test]
    fn a_name_is_the_last_common_one_else_the_organisations() {
        let one = |what: &[u8], tag: u8, text: &[u8]| {
            let mut pair = vec![OBJECT, what.len() as u8];
            pair.extend(what);
            pair.extend([tag, text.len() as u8]);
            pair.extend(text);
            let mut set = vec![0x31, pair.len() as u8 + 2, SEQUENCE, pair.len() as u8];
            set.extend(pair);
            set
        };
        let shop = one(ORGANISATION, 0x13, b"Shop");
        assert_eq!(name_in(&shop).as_deref(), Some("Shop"));
        let all = [one(COMMON, 0x0c, b"first"), one(COMMON, 0x1e, &[0, b'A', 0x30, 0x42]), shop].concat();
        assert_eq!(name_in(&all).as_deref(), Some("A\u{3042}"));
        assert_eq!((name_in(&[]), name_in(&all[..all.len() - 1])), (None, None));
    }

    /// A CA may carry somebody's mail address among its names: that makes it no server's.
    #[test]
    fn only_the_name_or_number_of_a_server_names_one() {
        assert_eq!(hosts(&[SEQUENCE, 3, 0x81, 1, b'a']), Some(false));
        assert_eq!(hosts(&[SEQUENCE, 6, 0x81, 1, b'a', HOST, 1, b'b']), Some(true));
        assert_eq!(hosts(&[SEQUENCE, 6, NUMBER, 4, 10, 0, 0, 1]), Some(true));
        assert_eq!((hosts(&[SEQUENCE, 0]), hosts(&[SEQUENCE, 3, HOST, 9, 1])), (Some(false), None));
    }

    #[test]
    fn a_certificate_that_is_cut_or_has_more_is_none() {
        let whole = cert("own.pem").to_vec();
        for end in 0..whole.len() {
            assert_eq!(read(&whole[..end]), None, "{end}");
        }
        let mut more = whole.clone();
        more.push(0);
        assert_eq!(read(&more), None);
        // Every byte turned another way: it may still be laid out as one, and nothing falls over.
        for at in 0..whole.len() {
            for bit in [1, 0x80, 0xff] {
                let mut other = whole.clone();
                other[at] ^= bit;
                let _ = read(&other);
            }
        }
    }

    fn time(tag: u8, text: &str) -> Option<i64> {
        let mut part = vec![tag, u8::try_from(text.len()).unwrap()];
        part.extend(text.as_bytes());
        Parts(&part).time()
    }

    #[test]
    fn a_time_is_read_to_the_second_and_none_that_does_not_exist() {
        assert_eq!(time(UTC_TIME, "700101000000Z"), Some(0));
        assert_eq!(time(UTC_TIME, "491231235959Z"), Some(2_524_607_999));
        assert_eq!(time(UTC_TIME, "500101000000Z"), Some(-631_152_000));
        assert_eq!(time(TIME, "20240229120000Z"), Some(1_709_208_000));
        assert_eq!(time(TIME, "20000301000000Z"), Some(951_868_800));
        assert_eq!(time(TIME, "99991231235959Z"), Some(253_402_300_799));
        for not in [
            "20230229120000Z",
            "21000229120000Z",
            "20231301000000Z",
            "20230001000000Z",
            "20230100000000Z",
            "20230431000000Z",
            "20230101240000Z",
            "20230101006000Z",
            "20230101000060Z",
            "20230101000000",
            "2023010100000Z",
            "20230101000000+",
            "202301010000 0Z",
        ] {
            assert_eq!(time(TIME, not), None, "{not}");
        }
        assert_eq!(time(UTC_TIME, "20230101000000Z"), None, "each way has its own length");
        assert_eq!(time(TIME, "230101000000Z"), None);
    }

    #[test]
    fn a_length_is_written_in_one_way_alone() {
        assert_eq!(Parts(&[4, 1, 7]).of(OCTETS), Some(&[7][..]));
        for not in
            [&[4, 0x81, 1, 7][..], &[4, 0x82, 0, 1, 7], &[4, 0x80, 7, 0, 0], &[4, 0x84, 0, 0, 0, 1, 7], &[4, 2, 7]]
        {
            assert_eq!(Parts(not).of(OCTETS), None, "{not:?}");
        }
    }

    /// Two of its marks with one name: which of them holds is nobody's guess.
    #[test]
    fn a_mark_that_is_there_twice_spoils_it() {
        assert_eq!(constraints(&[0x30, 3, 1, 1, 0xff]), Some(true));
        assert_eq!(constraints(&[0x30, 0]), Some(false));
        assert_eq!(constraints(&[0x30, 3, 1, 1, 1]), None);
        let names = cert("own.pem").to_vec();
        let at = names.windows(3).position(|w| w == NAMES).unwrap();
        let mut twice = names;
        twice[at + 2] = CONSTRAINTS[2];
        assert_eq!(read(&twice), None);
    }

    /// A number is no name, a star stands for one part of a name and never for none, and the name a certificate gives
    /// itself is nobody's: what a server is called by is among its other names alone.
    #[test]
    fn a_name_is_held_against_the_names_of_a_server_and_nothing_else() {
        let name = |n: &'static str| ServerName::try_from(n).unwrap();
        let now = UnixTime::since_unix_epoch(std::time::Duration::from_secs(1_798_000_000));
        let holds = |file: &str, n: &'static str| super::holds(&cert(file), &name(n), now).is_ok();
        // Made out to an IP address: good for that address, and for no name that is reached at it.
        assert!(holds("own-ip.pem", "127.0.0.1"));
        assert!(!holds("own-ip.pem", "arena.invalid") && !holds("own-ip.pem", "127.0.0.2"));
        assert!(!holds("own.pem", "127.0.0.1"));
        assert!(holds("own-wild.pem", "gateway.arena.invalid"));
        for not in ["arena.invalid", "a.gateway.arena.invalid", "arena.invalid.elsewhere.invalid", "invalid"] {
            assert!(!holds("own-wild.pem", not), "{not}");
        }
        // Called arena.invalid, and for no server.
        let common = read(&cert("own-common.pem")).unwrap();
        assert_eq!((common.name().as_deref(), common.named), (Some("arena.invalid"), false));
        assert!(!holds("own-common.pem", "arena.invalid") && !holds("own-bare.pem", "arena.invalid"));
        // Capitals are the same name; a name that only begins or ends like it is another.
        assert!(holds("own.pem", "ARENA.invalid"));
        for not in ["xarena.invalid", "arena.invalid.x", "x.arena.invalid", "arena.invalid.evil.example"] {
            assert!(!holds("own.pem", not), "{not}");
        }
    }

    /// Lengths that reach beyond the end, wrap round or are written longer than need be, and parts within parts
    /// without end: each is none, at once.
    #[test]
    fn a_hostile_shape_is_none_and_costs_nothing() {
        let began = std::time::Instant::now();
        let nested: Vec<u8> = [SEQUENCE, 0x83, 0xff, 0xff, 0xff].repeat(13_000);
        let endless: Vec<u8> = [SEQUENCE, 0x80].repeat(32_000);
        let wide: Vec<u8> = [SEQUENCE, 0x88, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff].repeat(6_000);
        for der in [&nested, &endless, &wide, &vec![SEQUENCE; 64_000], &vec![0xff; 64_000], &vec![0; 64_000]] {
            assert_eq!(read(der), None);
            assert!(!is_closed_key(der));
        }
        // A whole one with the length of its outermost part made larger, or smaller, by one.
        let whole = cert("own.pem").to_vec();
        for by in [1u8, 0xff] {
            let mut other = whole.clone();
            other[3] = other[3].wrapping_add(by);
            assert_eq!(read(&other), None);
        }
        // Every part of it cut out in turn, and every part said twice.
        for at in 0..whole.len() {
            for len in [1, 2, 4, 16] {
                let end = (at + len).min(whole.len());
                let cut = [&whole[..at], &whole[end..]].concat();
                let twice = [&whole[..end], &whole[at..]].concat();
                let _ = (read(&cut), read(&twice));
            }
        }
        assert!(began.elapsed() < std::time::Duration::from_secs(20), "{:?}", began.elapsed());
    }

    #[test]
    fn it_holds_for_its_names_in_its_time() {
        let name = |n: &'static str| ServerName::try_from(n).unwrap();
        let at = |s: i64| UnixTime::since_unix_epoch(std::time::Duration::from_secs(s.unsigned_abs()));
        let now = at(1_798_000_000);
        let (arena, gateway) = (name("arena.invalid"), name("gateway.arena.invalid"));
        assert!(holds(&cert("own.pem"), &arena, now).is_ok() && holds(&cert("own.pem"), &gateway, now).is_ok());
        let why = |cert: &CertificateDer<'_>, name: &ServerName<'_>, now| match holds(cert, name, now).unwrap_err() {
            Error::InvalidCertificate(e) => e,
            e => panic!("{e}"),
        };
        assert!(matches!(
            why(&cert("own-one-name.pem"), &gateway, now),
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        ));
        let old = cert("own-expired.pem");
        assert_eq!(why(&old, &arena, now), CertificateError::Expired);
        assert_eq!(why(&old, &arena, at(Y2020 - 1)), CertificateError::NotValidYet);
        assert_eq!(why(&old, &arena, at(Y2021 + 1)), CertificateError::Expired);
        assert!(holds(&old, &arena, at(Y2020)).is_ok() && holds(&old, &arena, at(Y2021)).is_ok());
    }
}
