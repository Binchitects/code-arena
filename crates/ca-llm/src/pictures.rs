//! Pictures in a message: what a file's first bytes say it is, its data URL, what a provider's list says of a model
//! that sees or does not, and a provider's words when it refuses one.

use base64::Engine;
use serde_json::Value;

/// The type of a picture a model is sent (PNG, JPEG, GIF, WebP), by its first bytes and never by its name; none for
/// anything else.
pub fn kind_of(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// A picture as a message holds it.
pub fn data_url(kind: &str, bytes: &[u8]) -> String {
    format!("data:{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// What a provider's list says of a model's sight, where it says anything: the kinds of input it takes
/// (`architecture.input_modalities`), or a flag of its own. A list of capabilities that does not name sight says
/// nothing: some servers name only what they know of.
pub(crate) fn listed_sight(m: &Value) -> Option<bool> {
    let inputs = m.pointer("/architecture/input_modalities").or_else(|| m.get("input_modalities"));
    if let Some(inputs) = inputs.and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return Some(inputs.iter().any(|i| i == "image"));
    }
    let flags = ["/capabilities/image_input/supported", "/capabilities/vision", "/supports_vision", "/vision"];
    if let Some(said) = flags.iter().find_map(|f| m.pointer(f)?.as_bool()) {
        return Some(said);
    }
    let named = m.get("capabilities")?.as_array()?;
    named.iter().any(|c| c == "multimodal" || c == "vision").then_some(true)
}

/// Whether a refusal's words are about the pictures of the request: read only where the request held one. Servers say
/// it each in their own way, some only that a message's content is to be a string.
pub(crate) fn refused(words: &str) -> bool {
    let words = words.to_ascii_lowercase();
    !words.contains("safeguard")
        && [
            "image",
            "picture",
            "multimodal",
            "multi-modal",
            "modalit",
            "mmproj",
            "must be a string",
            "expected a string",
            "valid string",
        ]
        .iter()
        .any(|w| words.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_picture_is_known_by_its_first_bytes() {
        assert_eq!(kind_of(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(kind_of(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(kind_of(b"GIF89a.."), Some("image/gif"));
        assert_eq!(kind_of(b"RIFF\x01\x02\x03\x04WEBPVP8 "), Some("image/webp"));
        for other in [b"RIFF\x01\x02\x03\x04WAVEfmt ".as_slice(), b"<svg/>", b"%PDF-1.7", b"BM", b""] {
            assert_eq!(kind_of(other), None);
        }
        assert_eq!(data_url("image/png", b"abc"), "data:image/png;base64,YWJj");
    }

    #[test]
    fn a_list_says_a_model_sees_or_does_not_or_nothing_at_all() {
        assert_eq!(listed_sight(&json!({"architecture": {"input_modalities": ["text", "image"]}})), Some(true));
        assert_eq!(listed_sight(&json!({"architecture": {"input_modalities": ["text"]}})), Some(false));
        assert_eq!(listed_sight(&json!({"capabilities": {"image_input": {"supported": true}}})), Some(true));
        assert_eq!(listed_sight(&json!({"supports_vision": false})), Some(false));
        assert_eq!(listed_sight(&json!({"capabilities": ["completion", "multimodal"]})), Some(true));
        assert_eq!(listed_sight(&json!({"capabilities": ["completion"]})), None);
        assert_eq!(listed_sight(&json!({"id": "m", "object": "model"})), None);
    }

    #[test]
    fn a_refusal_of_pictures_is_told_from_others() {
        for words in [
            "image input is not supported - hint: you may need to provide the mmproj",
            "At most 0 image(s) may be provided in one prompt.",
            "unknown variant `image_url`, expected `text`",
            "messages[1].content must be a string",
            "No endpoints found that support image input",
        ] {
            assert!(refused(words), "{words}");
        }
        for words in ["the model m does not exist", "insufficient_quota", "Safeguards refused the image"] {
            assert!(!refused(words), "{words}");
        }
    }
}
