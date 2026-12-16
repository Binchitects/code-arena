//! Code Arena's release key: what says a release's `SHA256SUMS` is the project's, wherever it was downloaded from.
//!
//! The release signs `SHA256SUMS` with the project's private key (ECDSA P-256 with SHA-256, the signature in DER, as
//! `openssl dgst -sha256 -sign` writes it) into `SHA256SUMS.sig`. The public keys this program takes are those in
//! the repository's `keys/release-keys.pem`, compiled in: none, one, or two (a second for a change of key), each a
//! `PUBLIC KEY` PEM block as `openssl pkey -pubout` writes it. The installers carry the same file, put in them by the
//! release (`scripts/release-keys.sh stamp`).
//!
//! With no key compiled in, the releases on GitHub are taken as before (checked against their `SHA256SUMS` only),
//! and an Arena's mirror of them is never used. With a key, both need a signature by it over the exact bytes of the
//! `SHA256SUMS` they serve. A file that holds anything but such keys refuses every update rather than count as none.

use base64::Engine;

/// The public keys as the repository keeps them.
pub const KEYS_PEM: &str = include_str!("../../../../keys/release-keys.pem");

/// What a P-256 public key's SubjectPublicKeyInfo holds before its point: the algorithm (id-ecPublicKey), the curve
/// (prime256v1) and the bit string's header.
const SPKI_P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce,
    0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// The most a signature over `SHA256SUMS` may be (a DER ECDSA P-256 signature is at most 72 bytes).
pub const MOST_SIGNATURE: u64 = 1024;

/// The release keys a program takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signing {
    /// None compiled in: GitHub's releases are taken on their `SHA256SUMS` alone, a mirror never.
    Absent,
    /// The keys (each an uncompressed P-256 point): one of them must have signed `SHA256SUMS`.
    Keys(Vec<Vec<u8>>),
    /// The key file could not be read as keys: every update is refused, saying why.
    Broken(String),
}

impl Signing {
    /// The keys compiled in.
    pub fn compiled() -> Self {
        Self::parse(KEYS_PEM)
    }

    /// The keys in `pem`: nothing (or white space only) is none; anything else must be `PUBLIC KEY` blocks of P-256
    /// keys and nothing between them.
    pub fn parse(pem: &str) -> Self {
        let mut keys = Vec::new();
        let mut rest = pem;
        loop {
            let trimmed = rest.trim_start();
            if trimmed.is_empty() {
                break;
            }
            let Some(body) = trimmed.strip_prefix("-----BEGIN PUBLIC KEY-----") else {
                return Self::Broken("the release key file holds something that is not a PUBLIC KEY block".into());
            };
            let Some((inside, after)) = body.split_once("-----END PUBLIC KEY-----") else {
                return Self::Broken("a PUBLIC KEY block in the release key file has no end".into());
            };
            let b64: String = inside.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            let Ok(der) = base64::engine::general_purpose::STANDARD.decode(b64) else {
                return Self::Broken("a release key is not base64".into());
            };
            match der.strip_prefix(&SPKI_P256[..]) {
                Some(point) if point.len() == 65 && point[0] == 4 => keys.push(point.to_vec()),
                _ => return Self::Broken("a release key is not an ECDSA P-256 public key".into()),
            }
            rest = after;
        }
        if keys.is_empty() { Self::Absent } else { Self::Keys(keys) }
    }

    /// Whether there is a key to check with.
    pub fn has_keys(&self) -> bool {
        matches!(self, Self::Keys(_))
    }

    /// Whether `signature` is one of the keys' over `message`.
    pub fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        let Self::Keys(keys) = self else { return false };
        keys.iter().any(|k| {
            ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_ASN1, k)
                .verify(message, signature)
                .is_ok()
        })
    }

    /// `sums` checked against `signature` (None: there was none), from `whence` ("GitHub", "your Arena's mirror"):
    /// Ok(true) when a key signed it, Ok(false) when there is no key to check with, or why it is refused.
    pub fn check(&self, sums: &[u8], signature: Option<&[u8]>, whence: &str) -> Result<bool, String> {
        match self {
            Self::Absent => Ok(false),
            Self::Broken(why) => Err(format!("This Code Arena's release key cannot be used ({why}): nothing changed.")),
            Self::Keys(_) => match signature {
                None => Err(format!(
                    "The SHA256SUMS from {whence} has no signature (SHA256SUMS.sig), and this Code Arena takes only \
                     releases signed with Code Arena's release key: nothing changed."
                )),
                Some(s) if self.verifies(sums, s) => Ok(true),
                Some(_) => Err(format!(
                    "The SHA256SUMS from {whence} is not signed with Code Arena's release key: it was refused, and \
                     nothing changed."
                )),
            },
        }
    }
}

/// A key pair made for one test run, never kept: its public key as the key file holds it, and what it signs.
#[cfg(test)]
pub struct Throwaway(ring::signature::EcdsaKeyPair);

#[cfg(test)]
impl Throwaway {
    pub fn new() -> Self {
        use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).expect("key");
        Self(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).expect("pair"))
    }

    /// The public key, as `openssl pkey -pubout` writes it.
    pub fn pem(&self) -> String {
        use ring::signature::KeyPair;
        let mut der = SPKI_P256.to_vec();
        der.extend_from_slice(self.0.public_key().as_ref());
        let b64 = base64::engine::general_purpose::STANDARD.encode(der);
        let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).expect("ascii")).collect();
        format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", lines.join("\n"))
    }

    pub fn signing(&self) -> Signing {
        Signing::parse(&self.pem())
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.0.sign(&ring::rand::SystemRandom::new(), message).expect("sign").as_ref().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_file_in_the_repository_is_empty_or_keys() {
        assert!(!matches!(Signing::compiled(), Signing::Broken(_)), "{:?}", Signing::compiled());
        assert_eq!(Signing::parse(""), Signing::Absent);
        assert_eq!(Signing::parse("\n  \r\n"), Signing::Absent);
    }

    #[test]
    fn only_a_signature_of_one_of_the_keys_over_the_exact_list_is_taken() {
        let (a, b) = (Throwaway::new(), Throwaway::new());
        let sums = b"0123  code-arena-9.9.9-linux-x64.tar.gz\n";
        let sig = a.sign(sums);
        assert!(a.signing().verifies(sums, &sig));
        assert_eq!(a.signing().check(sums, Some(&sig), "GitHub"), Ok(true));
        assert!(!b.signing().verifies(sums, &sig), "another key");
        let mut changed = sums.to_vec();
        changed[0] ^= 1;
        assert!(!a.signing().verifies(&changed, &sig), "the list changed");
        let mut flipped = sig.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert!(!a.signing().verifies(sums, &flipped), "a byte of the signature");
        assert!(!a.signing().verifies(sums, &sig[..sig.len() - 3]), "cut short");
        assert!(!a.signing().verifies(sums, b""), "empty");
        let e = a.signing().check(sums, None, "your Arena's mirror").expect_err("none");
        assert!(e.contains("has no signature") && e.contains("your Arena's mirror"), "{e}");
        let e = b.signing().check(sums, Some(&sig), "GitHub").expect_err("other key");
        assert!(e.contains("not signed with Code Arena's release key"), "{e}");
        // Two keys (a change of key): a signature by either is taken.
        let both = Signing::parse(&format!("{}\n{}", b.pem(), a.pem()));
        assert!(matches!(&both, Signing::Keys(k) if k.len() == 2), "{both:?}");
        assert!(both.verifies(sums, &sig) && both.verifies(sums, &b.sign(sums)));
        // No key: nothing is checked, and that is said by Ok(false).
        assert_eq!(Signing::Absent.check(sums, None, "GitHub"), Ok(false));
        assert!(!Signing::Absent.verifies(sums, &sig));
    }

    #[test]
    fn a_key_file_that_holds_anything_else_refuses_every_update() {
        let a = Throwaway::new();
        let pem = a.pem();
        for bad in [
            "not a key".to_string(),
            format!("# a comment\n{pem}"),
            format!("{pem}trailing words"),
            pem.replace("-----END PUBLIC KEY-----\n", ""),
            pem.replace("PUBLIC KEY", "RSA PUBLIC KEY"),
            "-----BEGIN PUBLIC KEY-----\n!!!!\n-----END PUBLIC KEY-----\n".to_string(),
            // An Ed25519 key is not a P-256 one.
            "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=\n-----END PUBLIC KEY-----\n"
                .to_string(),
        ] {
            let s = Signing::parse(&bad);
            assert!(matches!(s, Signing::Broken(_)), "{bad:?}: {s:?}");
            let e = s.check(b"x", Some(b"y"), "GitHub").expect_err("broken");
            assert!(e.contains("release key cannot be used"), "{e}");
            assert!(!s.has_keys());
        }
        assert!(a.signing().has_keys());
    }

    /// What CI does (`openssl dgst -sha256 -sign`, the key from `openssl pkey -pubout`) is what this checks. Needs
    /// openssl; without it the test says so and checks nothing.
    #[test]
    fn a_list_signed_by_openssl_is_taken() {
        use std::process::Command;
        if Command::new("openssl").arg("version").output().is_err() {
            eprintln!("openssl is not here: the signature openssl writes was not checked");
            return;
        }
        let dir = tempfile::tempdir().expect("dir");
        let d = dir.path();
        let run = |args: &[&str]| {
            let out = Command::new("openssl").args(args).current_dir(d).output().expect("openssl");
            assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        run(&["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", "key.pem"]);
        run(&["pkey", "-in", "key.pem", "-pubout", "-out", "pub.pem"]);
        let sums = b"abcd  code-arena-9.9.9-linux-x64.tar.gz\n";
        std::fs::write(d.join("SHA256SUMS"), sums).expect("write");
        run(&["dgst", "-sha256", "-sign", "key.pem", "-out", "SHA256SUMS.sig", "SHA256SUMS"]);
        let signing = Signing::parse(&std::fs::read_to_string(d.join("pub.pem")).expect("pub"));
        assert!(signing.has_keys(), "{signing:?}");
        let sig = std::fs::read(d.join("SHA256SUMS.sig")).expect("sig");
        assert_eq!(signing.check(sums, Some(&sig), "GitHub"), Ok(true));
        // And openssl takes what the throwaway key signs, as the key file holds it.
        let t = Throwaway::new();
        std::fs::write(d.join("t.pem"), t.pem()).expect("write");
        std::fs::write(d.join("t.sig"), t.sign(sums)).expect("write");
        run(&["dgst", "-sha256", "-verify", "t.pem", "-signature", "t.sig", "SHA256SUMS"]);
    }
}
