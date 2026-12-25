//! What the phone and the computer must have alike, written once: the pairing code's text ([`code`]), the texts that
//! are signed ([`texts`]), public keys and signatures ([`keys`]), the line's number and sizes ([`limits`]), and every
//! message with its fields ([`names`], [`shape`]). The computer's side (`crates/ca-cli/src/phone/`) uses this module
//! and nothing else of the crate. In words: docs/phone-protocol.md, whose lists are written from [`names`]; examples:
//! crates/ca-cli/tests/fixtures/phone/.

pub mod code;
pub mod keys;
pub mod limits;
pub mod names;
pub mod shape;
pub mod texts;
