//! The pairing code's text: what the QR code holds, and what is pasted where there is no camera. It is
//! `CODEARENA1:` and base64 (the kind for addresses, without `=`) of these bytes:
//!
//! | bytes | what |
//! |---|---|
//! | 1 | what it is for: 1 a phone is paired, 2 the computer's new addresses for a phone that is paired already |
//! | 32 | the SHA-256 of the computer's public key (its SPKI) |
//! | 16 | the secret; zeros in a code of kind 2 |
//! | 2 | the port, the higher byte first |
//! | 1 | how many addresses follow, 1 to 8 |
//! | each 5 or 17 | an address: `4` and its 4 bytes, or `6` and its 16 |
//! | 1 | the length of the computer's name in bytes, 0 to 64 |
//! | that many | the name, UTF-8 |
//! | 4 | the first four bytes of the SHA-256 of all before them: a text pasted in part is told from a whole one |

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// The word every code of this format begins with; its number is the format's, not the protocol's.
pub const BEGINS: &str = "CODEARENA1:";
/// What every code of ours begins with, whatever its format.
const OURS: &str = "CODEARENA";
/// The most addresses a code holds.
pub const ADDRESSES: usize = 8;
/// The longest name, in bytes.
pub const NAME: usize = 64;

/// What a code says.
#[derive(Clone, PartialEq, Eq)]
pub struct Code {
    /// The SHA-256 of the computer's public key: the app goes on with no other.
    pub computer: [u8; 32],
    /// The secret of a pairing; none: only the computer's present addresses, for a phone that is paired.
    pub secret: Option<[u8; 16]>,
    pub port: u16,
    /// Tried in this order.
    pub addresses: Vec<IpAddr>,
    pub name: String,
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let secret = self.secret.map(|_| "••••");
        let (port, addresses, name) = (self.port, &self.addresses, &self.name);
        write!(f, "Code {{ secret: {secret:?}, port: {port}, addresses: {addresses:?}, name: {name:?} }}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error("not a code of Code Arena")]
    NotOurs,
    #[error("a code of a newer Code Arena")]
    Newer,
    #[error("not the whole code")]
    Broken,
    /// Made with what a code cannot hold: no address, or port 0.
    #[error("a code needs an address and a port")]
    Nothing,
}

impl Code {
    /// The code's text. Addresses past the eighth are left out, and a name is cut to fit.
    pub fn text(&self) -> Result<String, CodeError> {
        if self.addresses.is_empty() || self.port == 0 {
            return Err(CodeError::Nothing);
        }
        let mut b = vec![if self.secret.is_some() { 1 } else { 2 }];
        b.extend(self.computer);
        b.extend(self.secret.unwrap_or_default());
        b.extend(self.port.to_be_bytes());
        let addresses = &self.addresses[..self.addresses.len().min(ADDRESSES)];
        b.push(addresses.len() as u8);
        for a in addresses {
            match a {
                IpAddr::V4(a) => {
                    b.push(4);
                    b.extend(a.octets());
                }
                IpAddr::V6(a) => {
                    b.push(6);
                    b.extend(a.octets());
                }
            }
        }
        let end = (0..=self.name.len().min(NAME)).rev().find(|n| self.name.is_char_boundary(*n)).unwrap_or(0);
        let name = &self.name[..end];
        b.push(name.len() as u8);
        b.extend(name.as_bytes());
        b.extend(&Sha256::digest(&b)[..4]);
        Ok(format!("{BEGINS}{}", URL_SAFE_NO_PAD.encode(b)))
    }

    /// A code read, from the camera or pasted: spaces and line ends in it are passed over.
    pub fn read(text: &str) -> Result<Code, CodeError> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let Some(rest) = text.strip_prefix(BEGINS) else {
            return Err(if text.starts_with(OURS) && text.contains(':') {
                CodeError::Newer
            } else {
                CodeError::NotOurs
            });
        };
        let all = URL_SAFE_NO_PAD.decode(rest).map_err(|_| CodeError::Broken)?;
        let (b, sum) = all.split_last_chunk::<4>().ok_or(CodeError::Broken)?;
        if Sha256::digest(b)[..4] != sum[..] {
            return Err(CodeError::Broken);
        }
        let mut b = Bytes(b);
        let kind = b.take::<1>()?[0];
        let (computer, secret) = (b.take::<32>()?, b.take::<16>()?);
        let port = u16::from_be_bytes(b.take()?);
        let count = usize::from(b.take::<1>()?[0]);
        if !(1..=ADDRESSES).contains(&count) || port == 0 {
            return Err(CodeError::Broken);
        }
        let mut addresses = Vec::with_capacity(count);
        for _ in 0..count {
            addresses.push(match b.take::<1>()?[0] {
                4 => IpAddr::V4(Ipv4Addr::from(b.take::<4>()?)),
                6 => IpAddr::V6(Ipv6Addr::from(b.take::<16>()?)),
                _ => return Err(CodeError::Broken),
            });
        }
        let length = usize::from(b.take::<1>()?[0]);
        if length != b.0.len() || length > NAME {
            return Err(CodeError::Broken);
        }
        let name = std::str::from_utf8(b.0).map_err(|_| CodeError::Broken)?.to_string();
        let secret = match kind {
            1 => Some(secret),
            2 => None,
            // The sum holds, so it is whole: a kind this build does not know.
            _ => return Err(CodeError::Newer),
        };
        Ok(Code { computer, secret, port, addresses, name })
    }
}

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], CodeError> {
        let (first, rest) = self.0.split_first_chunk::<N>().ok_or(CodeError::Broken)?;
        self.0 = rest;
        Ok(*first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code() -> Code {
        Code {
            computer: [7; 32],
            secret: Some([9; 16]),
            port: 47931,
            addresses: vec!["192.168.1.20".parse().expect("v4"), "fd00::1".parse().expect("v6")],
            name: "رایانه‌ی SHOP-PC".into(),
        }
    }

    #[test]
    fn a_code_reads_back_as_it_was_and_so_does_one_pasted_in_lines() {
        let text = code().text().expect("made");
        assert!(text.starts_with(BEGINS) && text.len() < 260, "{text}");
        assert_eq!(Code::read(&text), Ok(code()));
        let (a, b) = text.split_at(40);
        assert_eq!(Code::read(&format!(" {a}\r\n{b}\n")), Ok(code()));
        let again = Code { secret: None, ..code() };
        assert_eq!(Code::read(&again.text().expect("made")), Ok(again));
    }

    #[test]
    fn a_code_in_part_changed_of_another_or_of_a_newer_program_is_said_as_that() {
        let text = code().text().expect("made");
        for end in BEGINS.len()..text.len() {
            assert_eq!(Code::read(&text[..end]), Err(CodeError::Broken), "{end}");
        }
        let changed = text.replacen(&text[20..21], if &text[20..21] == "A" { "B" } else { "A" }, 1);
        assert!(Code::read(&changed).is_err());
        assert_eq!(Code::read("https://example.org/"), Err(CodeError::NotOurs));
        assert_eq!(Code::read(""), Err(CodeError::NotOurs));
        assert_eq!(Code::read("CODEARENA2:abc"), Err(CodeError::Newer));
    }

    #[test]
    fn a_name_too_long_is_cut_at_a_letter_and_no_address_makes_no_code() {
        let long = Code { name: "é".repeat(60), addresses: vec![[10, 0, 0, 1].into(); 12], ..code() };
        let read = Code::read(&long.text().expect("made")).expect("read");
        assert_eq!((read.name, read.addresses.len()), ("é".repeat(32), ADDRESSES));
        assert_eq!(Code { addresses: vec![], ..code() }.text(), Err(CodeError::Nothing));
        // A secret is never printed.
        let printed = format!("{:?}", code());
        assert!(printed.contains("••••") && !printed.contains("9, 9"), "{printed}");
    }
}
