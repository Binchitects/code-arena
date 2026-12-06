//! The windows models are known to have, for providers whose API does not say them (`/v1/models` of OpenAI's kind
//! lists ids only). Without it an unset window is the 32K fallback, and a 128K-1M model compacts at 26K.
//!
//! The values are the providers' published limits, rounded down where versions differ: a window too small only
//! compacts earlier, one too large is refused by the engine once and then learned (`engine-windows.json`).

use std::sync::LazyLock;

use regex::Regex;

/// A model's window and its longest answer, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub context: u64,
    pub max_output: Option<u64>,
}

const K: u64 = 1024;

/// Model-id patterns, the first that matches wins: the more particular ones come first. Ids are matched in lower
/// case, anywhere in the id, so `dash:qwen3-max`, `qwen/qwen3-coder` and a dated id all read.
const TABLE: &[(&str, u64, Option<u64>)] = &[
    // Qwen
    (r"qwen3-coder", 256 * K, Some(64 * K)),
    (r"qwen3-max", 256 * K, Some(32 * K)),
    (r"qwen3.*2507", 256 * K, Some(32 * K)),
    (r"qwen3", 128 * K, Some(32 * K)),
    (r"qwq", 128 * K, Some(32 * K)),
    (r"qwen-?2\.5", 128 * K, Some(8 * K)),
    (r"qwen-(plus|flash|turbo)", 128 * K, Some(32 * K)),
    // DeepSeek
    (r"deepseek.*(reasoner|-r1)", 128 * K, Some(64 * K)),
    (r"deepseek", 128 * K, Some(8 * K)),
    // Anthropic's, by the names of its models
    (r"opus-4(-0|-1|-2025)|4-opus|opus-4$", 200_000, Some(32_000)),
    (r"3-7-sonnet", 200_000, Some(64_000)),
    (r"3-5-(sonnet|haiku)", 200_000, Some(8_192)),
    (r"(opus|sonnet|haiku)-[4-9]|[4-9]-(opus|sonnet|haiku)", 200_000, Some(64_000)),
    (r"3-(opus|sonnet|haiku)", 200_000, Some(4_096)),
    (r"opus|sonnet|haiku", 200_000, None),
    // OpenAI
    (r"gpt-5", 400_000, Some(128_000)),
    (r"gpt-4\.1", 1_047_576, Some(32_768)),
    (r"gpt-4o|chatgpt-4o", 128_000, Some(16_384)),
    (r"gpt-4-turbo|gpt-4-\d{4}-preview", 128_000, Some(4_096)),
    (r"gpt-3\.5-turbo", 16_385, Some(4_096)),
    (r"gpt-oss", 128 * K, None),
    (r"(^|[^a-z])o[134](-mini|-pro|$|-\d)", 200_000, Some(100_000)),
    // Gemini
    (r"gemini-(2\.5|3)", 1_048_576, Some(64 * K)),
    (r"gemini", 1_048_576, Some(8 * K)),
    // Llama
    (r"llama-?3\.[1-3]", 128 * K, None),
    (r"llama-?3", 8 * K, None),
    // Mistral
    (r"mixtral", 32 * K, None),
    (r"codestral", 256_000, None),
    (r"mistral-large|mistral-nemo|devstral", 128 * K, None),
    (r"mistral-small", 32 * K, None),
    // GLM, Kimi
    (r"glm-4\.6", 200_000, Some(128 * K)),
    (r"glm-4", 128_000, None),
    (r"kimi-k2.*(0905|thinking)", 256 * K, None),
    (r"kimi-k2", 128 * K, None),
    (r"moonshot-v1-128k", 128 * K, None),
    (r"moonshot-v1-32k", 32 * K, None),
];

static COMPILED: LazyLock<Vec<(Regex, Limits)>> = LazyLock::new(|| {
    TABLE
        .iter()
        .map(|(p, context, max_output)| {
            (Regex::new(p).expect("a pattern of ours"), Limits { context: *context, max_output: *max_output })
        })
        .collect()
});

/// What is known of a model's window by its id, `None` for one that is not known. A provider's name before the
/// model's (`dash:qwen3-max`) does not matter.
pub fn known(id: &str) -> Option<Limits> {
    let id = id.to_ascii_lowercase();
    // The model's own name first (after a provider's), then the id whole (an Ollama tag is `qwen3:32b`).
    let own = id.split_once(':').map(|(_, rest)| rest);
    own.into_iter()
        .chain(Some(id.as_str()))
        .find_map(|name| COMPILED.iter().find(|(re, _)| re.is_match(name)).map(|(_, l)| *l))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Want = Option<(u64, Option<u64>)>;

    fn window(id: &str) -> Want {
        known(id).map(|l| (l.context, l.max_output))
    }

    #[test]
    fn ids_map_to_the_windows_listed() {
        let cases: [(&str, Want); 18] = [
            ("qwen3-coder-plus", Some((262_144, Some(65_536)))),
            ("dash:qwen3-max", Some((262_144, Some(32_768)))),
            ("qwen3-235b-a22b-instruct-2507", Some((262_144, Some(32_768)))),
            ("qwen/qwen3-32b", Some((131_072, Some(32_768)))),
            ("deepseek-chat", Some((131_072, Some(8_192)))),
            ("deepseek:deepseek-reasoner", Some((131_072, Some(65_536)))),
            ("sonnet-4-5-20250929", Some((200_000, Some(64_000)))),
            ("anthropic:opus-4-1-20250805", Some((200_000, Some(32_000)))),
            ("3-5-sonnet-20241022", Some((200_000, Some(8_192)))),
            ("openai:gpt-4.1-mini", Some((1_047_576, Some(32_768)))),
            ("gpt-4o-2024-08-06", Some((128_000, Some(16_384)))),
            ("gpt-5-codex", Some((400_000, Some(128_000)))),
            ("gemini-2.5-pro", Some((1_048_576, Some(65_536)))),
            ("meta-llama/Llama-3.3-70B-Instruct", Some((131_072, None))),
            ("mistral:mistral-large-latest", Some((131_072, None))),
            ("glm-4.6", Some((200_000, Some(131_072)))),
            ("kimi-k2-0905-preview", Some((262_144, None))),
            ("some-unknown-model-7b", None),
        ];
        for (id, want) in cases {
            assert_eq!(window(id), want, "{id}");
        }
    }

    #[test]
    fn an_ollama_tag_reads_whole_and_a_provider_prefix_is_skipped() {
        assert_eq!(window("qwen3:32b"), Some((131_072, Some(32_768))));
        assert_eq!(window("llama3.1:8b"), Some((131_072, None)));
        // A provider named like a model family does not decide it.
        assert_eq!(window("llama:qwen3-max"), Some((262_144, Some(32_768))));
        assert_eq!(window("Dash:Qwen3-Coder"), Some((262_144, Some(65_536))));
        assert_eq!(window(""), None);
        assert_eq!(window("o3"), Some((200_000, Some(100_000))));
        assert_eq!(window("gpt-4"), None);
    }
}
