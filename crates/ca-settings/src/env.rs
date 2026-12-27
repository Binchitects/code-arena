//! The environment, read once at start. Code Arena reads variables only through this, so a test can give any.

use std::collections::BTreeMap;

/// A snapshot of the variables Code Arena reads (the schema's and the connection's), taken once.
#[derive(Debug, Clone, Default)]
pub struct Env {
    vars: BTreeMap<String, String>,
}

/// The variables Code Arena reads that are not settings: the connection's, and where its folders are.
pub const CONNECTION_VARS: &[(&str, &str)] = &[
    ("ARENA_URL", "the Arena's address, for this run"),
    ("ARENA_API_KEY", "the API key, for this run (CI, scripts); never printed"),
    ("ARENA_GATEWAY_URL", "the gateway, when it is not at https://gateway.DOMAIN"),
    ("ARENA_MCP_URL", "Arena's tools, when they are not at https://DOMAIN/mcp"),
    (
        "ARENA_CORE_INTEL_URL",
        "Core Intel's tools, when not at the address Arena gives (else https://core-intel.DOMAIN/mcp)",
    ),
    ("ARENA_CA_CERT", "a CA file to trust besides the system's, for this run"),
    ("SSL_CERT_FILE", "a CA file to trust, read last"),
    ("CODE_ARENA_HOME", "one folder for settings and data (config/ and data/), for a portable copy"),
    ("XDG_CONFIG_HOME", "where settings go on Linux, as the system says"),
    ("XDG_DATA_HOME", "where data goes on Linux, as the system says"),
    ("XDG_RUNTIME_DIR", "where the person's sockets are (Podman's, Docker's), kept out of the sandbox"),
    ("DOCKER_HOST", "where Docker's engine is: a socket is kept out of the sandbox, an address is said by /sandbox"),
    ("CONTAINER_HOST", "where Podman's engine is, for the same"),
    ("CODE_ARENA_SANDBOX_HIDE", "more folders the agent's commands cannot see (a list as PATH is written)"),
    ("NO_COLOR", "no colours in the terminal"),
    ("TERM", "the terminal's kind, for the way it says a notice on the desktop (notify.desktop)"),
    ("TERM_PROGRAM", "the terminal's name, for the same"),
    ("TMUX", "set inside tmux, which passes no such notice on: the system's is used"),
    (
        "XDG_CURRENT_DESKTOP",
        "the desktop's name on Linux: only GNOME is asked whether motion is reduced, for the PET's character",
    ),
    (
        "CODE_ARENA_MANAGED_SETTINGS",
        "a managed settings file, read only where the system's place (/etc/code-arena/managed-settings.json) has none",
    ),
    ("ProgramData", "where Windows keeps the managed settings file (CodeArena\\managed-settings.json)"),
    (MCP_SERVED, "set by code-arena mcp serve for the MCP servers its tasks start: one that is it again takes no task"),
    (USAGE_LOG, "a file each request's counts are appended to, a JSON line each (never its words, never a key)"),
    ("ANTHROPIC_API_KEY", "Anthropic's key, for the provider anthropic; never printed"),
    ("OPENAI_API_KEY", "OpenAI's key, for the provider openai; never printed"),
    ("DEEPSEEK_API_KEY", "DeepSeek's key, for the provider deepseek; never printed"),
    ("OPENROUTER_API_KEY", "OpenRouter's key, for the provider openrouter; never printed"),
    ("MISTRAL_API_KEY", "Mistral's key, for the provider mistral; never printed"),
    ("OLLAMA_API_KEY", "a key for an Ollama that asks for one (most do not)"),
    (
        "CONTEXT7_API_KEY",
        "Context7's key, for mcp.context7 (optional: without one it answers at a lower rate); never printed",
    ),
    ("CODE_ARENA_SSH", "the ssh program SSH hosts are reached with, when it is not the system's ssh"),
    (ASK, "set by code-arena for the ssh it starts: which window a question of ssh's is asked in"),
    (
        LOGIN_ENV,
        "set by code-arena for a window's session on an SSH host: how it came by the variables of the person's login shell",
    ),
    ("CODE_ARENA_REMOTE_BUILDS", "a folder of static builds to upload to SSH hosts, looked in first"),
    (MEMDIAG, "1: the window prints a line of its memory counts to stderr each second (a diagnostic)"),
    (MEMDIAG_CMD, "the file the memory diagnostic reads its commands from (default /tmp/code-arena-memdiag.cmd)"),
    (MEMDIAG_TRIM, "1: the memory diagnostic gives freed memory back as the thread is cleared"),
    (
        UPDATE_RELEASES,
        "for tests: a server on this computer (http://127.0.0.1:PORT) asked in place of Code Arena's releases on \
         github.com; any other address is not taken",
    ),
    (HOLD_LIMIT, "for tests: milliseconds in place of remote.keepAfterDrop's minutes, where that is longer"),
    (HOLD_LOOK, "for tests: milliseconds between two looks at a session that goes on without its window"),
];

/// The variable by which this program knows that ssh runs it to ask something (`SSH_ASKPASS`), and for which window.
pub const ASK: &str = "CODE_ARENA_ASK";

/// The variable a window's driver on a host starts itself anew with, once it asked the login shell for its variables.
pub const LOGIN_ENV: &str = "CODE_ARENA_LOGIN_ENV";

/// The variables that give a test a session on a host that ends sooner without its window.
pub const HOLD_LIMIT: &str = "CODE_ARENA_HOLD_LIMIT_MS";
pub const HOLD_LOOK: &str = "CODE_ARENA_HOLD_LOOK_MS";

/// The variable that puts a test's server on this computer in place of Code Arena's releases on GitHub.
pub const UPDATE_RELEASES: &str = "CODE_ARENA_UPDATE_RELEASES";

/// The variables of the window's memory diagnostic (`ca-native`'s `memdiag`).
pub const MEMDIAG: &str = "CODE_ARENA_MEMDIAG";
pub const MEMDIAG_CMD: &str = "CODE_ARENA_MEMDIAG_CMD";
pub const MEMDIAG_TRIM: &str = "CODE_ARENA_MEMDIAG_TRIM";

/// The variable that marks what a task of `code-arena mcp serve` started.
pub const MCP_SERVED: &str = "CODE_ARENA_MCP_SERVED";

/// The variable that names the usage log.
pub const USAGE_LOG: &str = "CODE_ARENA_USAGE_LOG";

/// The providers known by name and the variable that holds each one's key (the same as `ca_llm::providers::KNOWN`).
pub const PROVIDER_KEYS: &[(&str, &str)] = &[
    ("anthropic", "ANTHROPIC_API_KEY"),
    ("openai", "OPENAI_API_KEY"),
    ("deepseek", "DEEPSEEK_API_KEY"),
    ("openrouter", "OPENROUTER_API_KEY"),
    ("mistral", "MISTRAL_API_KEY"),
    ("ollama", "OLLAMA_API_KEY"),
];

impl Env {
    /// The process's own environment: only the variables Code Arena knows, so nothing else is kept in memory.
    pub fn from_process() -> Self {
        let mut vars = BTreeMap::new();
        let known =
            crate::schema::ALL.iter().filter_map(|s| s.env).chain(CONNECTION_VARS.iter().map(|(name, _)| *name));
        for name in known {
            if let Ok(value) = std::env::var(name) {
                vars.insert(name.to_string(), value);
            }
        }
        Self { vars }
    }

    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self { vars: pairs.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    }

    /// A variable's value; an empty one counts as not set.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }
}

/// `${NAME}` in an MCP server's `env` or `headers`, taken from the environment, so tokens stay out of settings
/// files. Names that are not set (or set empty) come back in the second list (and expand to nothing).
pub fn expand(text: &str) -> (String, Vec<String>) {
    expand_with(text, named)
}

/// A variable the person names in their settings (`${NAME}` in an MCP server's `env` or `headers`).
pub fn named(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// [`expand`], each name's value as `var` gives it (an empty one counts as not set, as everywhere).
pub fn expand_with(text: &str, var: impl Fn(&str) -> Option<String>) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut missing = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match var(name).filter(|v| !v.is_empty()) {
                    Some(v) => out.push_str(&v),
                    None => missing.push(name.to_string()),
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    (out, missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_not_set_expand_to_nothing_and_are_said() {
        let (text, missing) = expand("Bearer ${CODE_ARENA_TEST_SURELY_UNSET} and ${unclosed");
        assert_eq!(text, "Bearer  and ${unclosed");
        assert_eq!(missing, vec!["CODE_ARENA_TEST_SURELY_UNSET"]);
    }

    #[test]
    fn a_name_set_empty_counts_as_not_set() {
        let var = |n: &str| match n {
            "EMPTY" => Some(String::new()),
            "KEY" => Some("k1".to_string()),
            _ => None,
        };
        assert_eq!(expand_with("Bearer ${EMPTY}", var), ("Bearer ".to_string(), vec!["EMPTY".to_string()]));
        assert_eq!(expand_with("Bearer ${KEY}", var), ("Bearer k1".to_string(), vec![]));
    }
}
