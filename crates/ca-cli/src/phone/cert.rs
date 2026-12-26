//! The computer's own key for phones (P-256, made with `ring`, in the data folder's `phone/`, for the person alone) and
//! a certificate that holds it, made anew at each start: the app looks at the key and never at a name or a date.
//!
//! The certificate is written here in DER, byte by byte: it is one short shape, always the same, and no crate for it is
//! in the program.

use std::path::Path;

use ca_phone::wire::keys;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

/// The key's file in the folder of phones (PKCS #8, DER).
pub const FILE: &str = "key.der";

/// The computer's key.
pub struct Key {
    pkcs8: Vec<u8>,
    pair: EcdsaKeyPair,
    /// The public half: SPKI in DER.
    spki: Vec<u8>,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(••••)")
    }
}

impl Key {
    pub fn made() -> Result<Key, String> {
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
            .map_err(|_| "This computer gave no random numbers for a key.".to_string())?;
        Key::read(made.as_ref().to_vec())
    }

    fn read(pkcs8: Vec<u8>) -> Result<Key, String> {
        let not = |_| "it is not a key Code Arena made".to_string();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8, &SystemRandom::new());
        let pair = pair.map_err(|e| not(e.to_string()))?;
        let spki = keys::spki_of(pair.public_key().as_ref()).map_err(|e| not(e.to_string()))?;
        Ok(Key { pkcs8, pair, spki })
    }

    /// The one in `folder`, made there when there is none. A file that is no key is not written over: every phone would
    /// be shut out by a new one.
    pub fn of(folder: &Path) -> Result<Key, String> {
        let file = folder.join(FILE);
        match std::fs::read(&file) {
            Ok(bytes) => Key::read(bytes).map_err(|e| {
                format!(
                    "{}: {e}. code-arena phone remove --all makes a new one, and no phone is paired then.",
                    file.display()
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = Key::made()?;
                key.keep(folder)?;
                Ok(key)
            }
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub fn keep(&self, folder: &Path) -> Result<(), String> {
        let file = folder.join(FILE);
        ca_core::durable::write_private(&file, &self.pkcs8).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The SHA-256 of the public half: what a pairing code holds and the app compares.
    pub fn hash(&self) -> [u8; 32] {
        keys::hash(&self.spki)
    }

    /// The public half: SPKI in DER.
    pub fn public(&self) -> Vec<u8> {
        self.spki.clone()
    }

    pub fn private(&self) -> PrivatePkcs8KeyDer<'static> {
        self.pkcs8.clone().into()
    }

    /// A certificate that holds the key and is signed by it. It names nobody and is of no use for anything else: what
    /// counts is the key, and that the other end holds its private half.
    pub fn certificate(&self) -> Result<CertificateDer<'static>, String> {
        let no_random = |_| "This computer gave no random numbers for a certificate.".to_string();
        let mut serial = [0u8; 8];
        SystemRandom::new().fill(&mut serial).map_err(no_random)?;
        // A positive number, written as short as it can be: its first byte is neither 0 nor above 0x7f.
        serial[0] = serial[0] & 0x3f | 0x40;
        let name =
            tlv(SEQUENCE, &tlv(SET, &tlv(SEQUENCE, &[tlv(OID, &COMMON_NAME), tlv(UTF8, b"Code Arena")].concat())));
        let sort = tlv(SEQUENCE, &tlv(OID, &ECDSA_WITH_SHA256));
        // From 2020 on and without an end (RFC 5280, 4.1.2.5): nobody asks for a date, and a clock may be wrong.
        let dates = [tlv(UTC_TIME, b"200101000000Z"), tlv(GENERALIZED_TIME, b"99991231235959Z")].concat();
        let body = [
            tlv(VERSION, &tlv(INTEGER, &[2])),
            tlv(INTEGER, &serial),
            sort.clone(),
            name.clone(),
            tlv(SEQUENCE, &dates),
            name,
            self.spki.clone(),
        ];
        let body = tlv(SEQUENCE, &body.concat());
        let signature = self.pair.sign(&SystemRandom::new(), &body).map_err(no_random)?;
        // A string of bits that uses all of its last byte.
        let signature = tlv(BITS, &[&[0], signature.as_ref()].concat());
        Ok(tlv(SEQUENCE, &[body, sort, signature].concat()).into())
    }
}

const INTEGER: u8 = 0x02;
const BITS: u8 = 0x03;
const OID: u8 = 0x06;
const UTF8: u8 = 0x0c;
const UTC_TIME: u8 = 0x17;
const GENERALIZED_TIME: u8 = 0x18;
const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
/// The certificate's version, which stands in a field of its own.
const VERSION: u8 = 0xa0;
/// 2.5.4.3
const COMMON_NAME: [u8; 3] = [0x55, 0x04, 0x03];
/// 1.2.840.10045.4.3.2
const ECDSA_WITH_SHA256: [u8; 8] = [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];

/// One value of DER: what it is, how long, and its bytes.
fn tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match value.len() {
        n @ 0..=0x7f => out.push(n as u8),
        n @ 0x80..=0xff => out.extend([0x81, n as u8]),
        // The longest here is a certificate of some 300 bytes.
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(value);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_certificate_holds_the_key_and_is_signed_by_it() {
        let key = Key::made().expect("a key");
        let der = key.certificate().expect("a certificate");
        let cert = webpki::EndEntityCert::try_from(&der).expect("read as every TLS library reads it");
        assert_eq!(cert.subject_public_key_info().as_ref(), key.spki);
        // Its own signature, over its body, by its own key: der is 30 82 LL LL, then the body.
        let whole = &der[4..];
        let length = match whole[..4] {
            [0x30, 0x81, n, _] => 3 + usize::from(n),
            [0x30, 0x82, a, b] => 4 + usize::from(u16::from_be_bytes([a, b])),
            _ => panic!("no body"),
        };
        let (body, rest) = whole.split_at(length);
        let signature = &rest[tlv(SEQUENCE, &tlv(OID, &ECDSA_WITH_SHA256)).len()..];
        assert_eq!(signature[0], BITS);
        assert_eq!(keys::check(&key.spki, body, &signature[3..]), Ok(()));
    }

    #[test]
    fn the_key_is_made_once_for_the_person_alone_and_a_spoilt_one_is_not_written_over() {
        let folder = tempfile::tempdir().expect("folder");
        let at = folder.path().join("phone");
        let first = Key::of(&at).expect("made").hash();
        assert_eq!(Key::of(&at).expect("read").hash(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(at.join(FILE)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(at.join(FILE), "not a key").expect("written");
        assert!(Key::of(&at).expect_err("no key").contains("remove --all"));
        assert_eq!(std::fs::read(at.join(FILE)).expect("there"), b"not a key");
    }

    #[test]
    fn a_length_is_written_as_short_as_it_can_be() {
        assert_eq!(tlv(4, &[7; 0x7f])[..3], [4, 0x7f, 7]);
        assert_eq!(tlv(4, &[7; 0x80])[..3], [4, 0x81, 0x80]);
        assert_eq!(tlv(4, &[7; 0x123])[..4], [4, 0x82, 1, 0x23]);
    }
}
