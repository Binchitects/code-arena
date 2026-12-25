//! The paired phones: kept in the data folder's `phone/phones.json`, for the person alone. Nothing is kept yet.

use serde::{Deserialize, Serialize};

/// A paired phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    /// `wire::keys::phone_id` of `who`.
    pub id: String,
    pub name: String,
    /// Its public keys, SPKI in DER, in base64.
    pub who: String,
    pub yes: String,
    /// `look`, `answer`, `work`.
    pub rights: Vec<String>,
    /// Milliseconds since 1970.
    pub added: i64,
    #[serde(default)]
    pub seen: i64,
}
