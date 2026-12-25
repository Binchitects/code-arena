//! Public keys and signatures as they travel: a key as SPKI in DER, a signature as ECDSA P-256 with SHA-256 in DER,
//! which is what Android's keystore gives. Checked with ring.

use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use sha2::{Digest, Sha256};

/// What every P-256 key's SPKI begins with: the two names (an elliptic key, the curve), then a point of 65 bytes.
const HEAD: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce,
    0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
/// A P-256 key's SPKI, whole.
pub const SPKI: usize = HEAD.len() + 65;
/// The longest signature in DER.
pub const SIGNATURE: usize = 72;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("not a P-256 public key")]
    NotP256,
    #[error("the signature is not that key's")]
    NotSigned,
}

/// The point of a P-256 public key: 65 bytes, uncompressed.
pub fn point(spki: &[u8]) -> Result<&[u8], KeyError> {
    match spki.strip_prefix(&HEAD) {
        Some(point) if point.len() == 65 && point[0] == 4 => Ok(point),
        _ => Err(KeyError::NotP256),
    }
}

/// The SPKI of a point of 65 bytes, uncompressed: how ring gives a key it made.
pub fn spki_of(point: &[u8]) -> Result<Vec<u8>, KeyError> {
    let whole = [&HEAD[..], point].concat();
    self::point(&whole).map(|_| ())?;
    Ok(whole)
}

/// Whether `signature` is `spki`'s over `text`.
pub fn check(spki: &[u8], text: &[u8], signature: &[u8]) -> Result<(), KeyError> {
    let key = UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point(spki)?);
    key.verify(text, signature).map_err(|_| KeyError::NotSigned)
}

/// A key's SHA-256: the computer's is in the pairing code and compared at every handshake.
pub fn hash(spki: &[u8]) -> [u8; 32] {
    Sha256::digest(spki).into()
}

/// A phone's id: the first 16 bytes of the SHA-256 of its key "who", as 32 hex digits. Both sides work it out.
pub fn phone_id(who: &[u8]) -> String {
    hash(who)[..16].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

    use super::*;

    /// A key made here, as its SPKI and what signs with it.
    pub(crate) fn made() -> (Vec<u8>, EcdsaKeyPair) {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).expect("made");
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).expect("read");
        (spki_of(pair.public_key().as_ref()).expect("a point"), pair)
    }

    #[test]
    fn a_signature_holds_for_its_key_and_its_text_alone() {
        let ((key, pair), (other, _)) = (made(), made());
        let signature = pair.sign(&SystemRandom::new(), b"text").expect("signed");
        let signature = signature.as_ref();
        assert!(signature.len() <= SIGNATURE);
        assert_eq!(check(&key, b"text", signature), Ok(()));
        assert_eq!(check(&key, b"Text", signature), Err(KeyError::NotSigned));
        assert_eq!(check(&other, b"text", signature), Err(KeyError::NotSigned));
        assert_eq!(check(&key, b"text", &signature[1..]), Err(KeyError::NotSigned));
        assert_eq!(check(&key, b"text", b""), Err(KeyError::NotSigned));
    }

    #[test]
    fn only_a_whole_p256_key_is_one() {
        let (key, _) = made();
        assert_eq!((key.len(), point(&key).map(<[u8]>::len)), (SPKI, Ok(65)));
        for wrong in [&key[1..], &key[..SPKI - 1], &[&key[..], &[0]].concat(), &[0u8; SPKI], b""] {
            assert_eq!(point(wrong), Err(KeyError::NotP256));
        }
        // A point written short (compressed) is not taken.
        let mut short = key.clone();
        short[HEAD.len()] = 2;
        assert_eq!(point(&short), Err(KeyError::NotP256));
        assert_eq!(phone_id(&key).len(), 32);
        assert_ne!(phone_id(&key), phone_id(&made().0));
    }
}
