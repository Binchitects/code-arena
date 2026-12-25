//! The bytes that are signed, and the six digits. Each text begins with a line of its own that names its use and the
//! protocol's number, so that a signature given for one use is worth nothing for another; then each part with its
//! length before it (four bytes, the highest first), so that no two sets of parts make the same bytes.

use sha2::{Digest, Sha256};

const WHO: &str = "code-arena phone 1 who\n";
const PAIR: &str = "code-arena phone 1 pair\n";
const YES: &str = "code-arena phone 1 yes\n";
const DIGITS: &str = "code-arena phone 1 digits\n";

fn made(label: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = label.as_bytes().to_vec();
    for part in parts {
        // A part is a line's at most: far below four bytes' reach.
        out.extend_from_slice(&u32::try_from(part.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}

/// What the key "who" signs at each sign-in: the SHA-256 of the computer's public key, the computer's random bytes
/// (`phone_challenge.nonce`), the phone's id.
pub fn who(computer: &[u8; 32], nonce: &[u8; 32], id: &str) -> Vec<u8> {
    made(WHO, &[computer, nonce, id.as_bytes()])
}

/// What the key "who" signs to pair: beside the computer and its random bytes the code's secret, the phone's name and
/// both its public keys (SPKI).
pub fn pair(computer: &[u8; 32], nonce: &[u8; 32], secret: &[u8; 16], name: &str, who: &[u8], yes: &[u8]) -> Vec<u8> {
    made(PAIR, &[computer, nonce, secret, name.as_bytes(), who, yes])
}

/// What the key "yes" signs to allow one call once: the computer, this line's random bytes (those of its sign-in), the
/// session, the question's id, the word `yes`, and the SHA-256 of the question's string as it came (`phone_ask.body`,
/// the string's own UTF-8 bytes after JSON's strokes are taken off, and nothing changed in them).
pub fn yes(computer: &[u8; 32], nonce: &[u8; 32], session: &str, id: &str, body: &str) -> Vec<u8> {
    made(YES, &[computer, nonce, session.as_bytes(), id.as_bytes(), b"yes", &of_body(body)])
}

/// The SHA-256 of a question's string.
pub fn of_body(body: &str) -> [u8; 32] {
    Sha256::digest(body.as_bytes()).into()
}

/// The six digits both sides show while a phone is paired, made from its two public keys, the code's secret and the
/// computer's key: the first eight bytes of the SHA-256, the highest first, modulo a million.
pub fn digits(computer: &[u8; 32], secret: &[u8; 16], who: &[u8], yes: &[u8]) -> String {
    let hash = Sha256::digest(made(DIGITS, &[computer, secret, who, yes]));
    let first = hash.iter().take(8).fold(0u64, |n, b| n << 8 | u64::from(*b));
    format!("{:06}", first % 1_000_000)
}

/// The digits as they are read: `493 201`.
pub fn spaced(digits: &str) -> String {
    match digits.split_at_checked(3) {
        Some((a, b)) if !b.is_empty() => format!("{a} {b}"),
        _ => digits.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_its_name_and_each_part_with_its_length() {
        let text = who(&[1; 32], &[2; 32], "ab");
        let mut want = b"code-arena phone 1 who\n".to_vec();
        want.extend([0, 0, 0, 32]);
        want.extend([1; 32]);
        want.extend([0, 0, 0, 32]);
        want.extend([2; 32]);
        want.extend([0, 0, 0, 2, b'a', b'b']);
        assert_eq!(text, want);
    }

    #[test]
    fn what_moves_between_two_parts_makes_other_bytes() {
        let of = |session: &str, id: &str| yes(&[0; 32], &[0; 32], session, id, "{}");
        assert_ne!(of("ab", "c"), of("a", "bc"));
        assert_ne!(yes(&[0; 32], &[0; 32], "s", "i", "{}"), yes(&[0; 32], &[0; 32], "s", "i", "{ }"));
    }

    #[test]
    fn six_digits_are_always_six() {
        for n in 0..200u8 {
            let d = digits(&[n; 32], &[n; 16], &[n], &[n]);
            assert!(d.len() == 6 && d.bytes().all(|b| b.is_ascii_digit()), "{d}");
        }
        assert_eq!(spaced("493201"), "493 201");
    }
}
