//! The schema: every setting Code Arena reads, with its kind, default, description, where it may be set and the
//! environment variable that overrides it. The Settings editor is built from [`ALL`]; nothing is hidden.

use serde_json::Value;

/// What a setting's value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    String,
    Integer {
        min: i64,
        max: i64,
    },
    /// A number, whole or not (a font's size, a zoom level). Its bounds are whole numbers; `i64::MIN` and
    /// `i64::MAX` are no bound, here and in `Integer`.
    Number {
        min: i64,
        max: i64,
    },
    /// One of these words.
    Enum(&'static [&'static str]),
    /// True, false, or one of these words (VS Code's `git.autoRepositoryDetection`).
    BoolOr(&'static [&'static str]),
    StringList,
    /// A list of numbers (the editor's rulers).
    NumberList,
    /// A JSON object of the setting's own shape (MCP servers, rules…).
    Object,
}

/// Where a setting may be set. A project's file cannot set what is the person's alone: a repository someone cloned
/// must not change how Code Arena treats them (its mode, its commands).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The person's settings.json only.
    User,
    /// The person's, and the project's `.code-arena/settings.json` and `.vscode/settings.json`.
    Project,
    /// As `Project`, and for one language besides: in a `"[python]": {…}` block of any of those files, which wins
    /// over the same setting outside a block.
    Language,
}

#[derive(Debug)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    /// The default, as JSON text.
    pub default: &'static str,
    pub description: &'static str,
    pub scope: Scope,
    /// The variable that overrides it for one run.
    pub env: Option<&'static str>,
    /// The Settings editor's section.
    pub section: &'static str,
}

impl Setting {
    pub fn default_value(&self) -> Value {
        serde_json::from_str(self.default).unwrap_or(Value::Null)
    }

    /// Whether a value is of this setting's kind.
    pub fn accepts(&self, value: &Value) -> bool {
        match self.kind {
            Kind::Bool => value.is_boolean(),
            Kind::String => value.is_string() || value.is_null(),
            Kind::Integer { min, max } => value.as_i64().is_some_and(|n| (min..=max).contains(&n)),
            Kind::Number { min, max } => value.as_f64().is_some_and(|n| n >= min as f64 && n <= max as f64),
            Kind::Enum(words) => value.as_str().is_some_and(|w| words.contains(&w)),
            Kind::BoolOr(words) => value.is_boolean() || value.as_str().is_some_and(|w| words.contains(&w)),
            Kind::StringList => value.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
            Kind::NumberList => value.as_array().is_some_and(|a| a.iter().all(Value::is_number)),
            Kind::Object => value.is_object(),
        }
    }

    /// Why a value is not of this setting's kind, as a settings file's problems say it; `None` when it is.
    pub fn refuses(&self, value: &Value) -> Option<String> {
        if self.accepts(value) {
            return None;
        }
        let key = self.key;
        let words = |w: &[&str]| w.iter().map(|e| format!("{e:?}")).collect::<Vec<_>>().join(", ");
        let bound = |b: Option<i64>| b.map_or_else(|| "…".to_string(), |n| n.to_string());
        Some(match self.kind {
            Kind::Bool => format!("\"{key}\" takes true or false."),
            Kind::String => format!("\"{key}\" takes a string."),
            Kind::Integer { .. } | Kind::Number { .. } => {
                let whole = matches!(self.kind, Kind::Integer { .. });
                let (min, max) = self.bounds();
                match value {
                    Value::Number(n) if !whole || n.is_i64() || n.is_u64() => {
                        format!("\"{key}\" is from {} to {}.", bound(min), bound(max))
                    }
                    _ if whole => format!("\"{key}\" takes a whole number."),
                    _ => format!("\"{key}\" takes a number."),
                }
            }
            Kind::Enum(w) => format!("\"{key}\" is one of {}.", words(w)),
            Kind::BoolOr(w) => format!("\"{key}\" is true, false or one of {}.", words(w)),
            Kind::StringList => format!("\"{key}\" is a list of strings."),
            Kind::NumberList => format!("\"{key}\" is a list of numbers."),
            Kind::Object => format!("\"{key}\" takes an object."),
        })
    }

    /// The least and the most a number may be (none: no bound that way).
    pub fn bounds(&self) -> (Option<i64>, Option<i64>) {
        match self.kind {
            Kind::Integer { min, max } | Kind::Number { min, max } => {
                ((min != i64::MIN).then_some(min), (max != i64::MAX).then_some(max))
            }
            _ => (None, None),
        }
    }

    /// Whether a project's settings file may set it (else it is the person's alone).
    pub fn for_project(&self) -> bool {
        self.scope != Scope::User
    }

    /// Whether it may be set for one language, in a `"[python]": {…}` block.
    pub fn for_language(&self) -> bool {
        self.scope == Scope::Language
    }

    /// A variable's text as this setting's value: `true`/`false`/`1`/`0` for a bool, a number, a word, a
    /// list split by the system's path separator.
    pub fn parse_env(&self, text: &str) -> Option<Value> {
        let value = match self.kind {
            Kind::Bool => match text.to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => Value::Bool(true),
                "0" | "false" | "no" | "off" => Value::Bool(false),
                _ => return None,
            },
            Kind::String | Kind::Enum(_) => Value::String(text.to_string()),
            Kind::BoolOr(_) => match text.to_ascii_lowercase().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => Value::String(text.to_string()),
            },
            Kind::Integer { .. } => Value::from(text.trim().parse::<i64>().ok()?),
            Kind::Number { .. } => Value::from(text.trim().parse::<f64>().ok()?),
            Kind::StringList => Value::Array(
                std::env::split_paths(text).map(|p| Value::String(p.to_string_lossy().into_owned())).collect(),
            ),
            Kind::NumberList | Kind::Object => serde_json::from_str(text).ok()?,
        };
        self.accepts(&value).then_some(value)
    }
}

pub static MODEL: Setting = Setting {
    key: "agent.model",
    kind: Kind::String,
    default: "null",
    description: "The model the agent answers with (as the gateway lists it, or provider:model). Empty: the first the gateway lists.",
    scope: Scope::User,
    env: Some("ARENA_MODEL"),
    section: "Agent",
};

pub static MODE: Setting = Setting {
    key: "agent.mode",
    kind: Kind::Enum(&["ask", "auto-edit", "plan", "yolo"]),
    default: r#""ask""#,
    description: "What runs without asking: ask (reads only), auto-edit (and file edits), plan (reads only; changes are refused), yolo (everything: for a folder you can throw away).",
    scope: Scope::User,
    env: Some("CODE_ARENA_MODE"),
    section: "Agent",
};

pub static THINKING: Setting = Setting {
    key: "agent.thinking",
    kind: Kind::Enum(&["default", "off", "low", "medium", "high", "xhigh", "max"]),
    default: r#""default""#,
    description: "How much the model thinks: default is the Arena's default level (on its models), else the model's own. A level the model does not offer is sent as the nearest lower one it does; the model menu lists each model's levels.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static TEAM_MODE: Setting = Setting {
    key: "agent.teamMode",
    kind: Kind::Bool,
    default: "false",
    description: "Team mode: for a larger task the agent thinks at its model's highest level, plans, hands independent parts to sub-agents that work at once, and has a fresh read-only checker look for what is wrong before it answers. Takes longer and uses many more tokens (each sub-agent reads its own prompt and files). Not used for a model whose window is under 40,000 tokens.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static TEAM_AGENTS: Setting = Setting {
    key: "agent.teamAgents",
    kind: Kind::Integer { min: 1, max: 16 },
    default: "6",
    description: "In team mode, how many sub-agents one message may start (four work at once at most).",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static CONTEXT: Setting = Setting {
    key: "agent.context",
    kind: Kind::Integer { min: 0, max: 10_000_000 },
    default: "0",
    description: "The model's window in tokens, when the gateway does not say it (0: as the gateway says, else 32,768).",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static SHELL: Setting = Setting {
    key: "tools.shell",
    kind: Kind::String,
    default: "null",
    description: "The shell the agent's run_shell uses (a path or a name on PATH). Empty: bash, else sh; on Windows Git's bash, else PowerShell 7, else cmd.exe.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static SHELL_TIMEOUT: Setting = Setting {
    key: "tools.shellTimeout",
    kind: Kind::Integer { min: 1, max: 600 },
    default: "120",
    description: "Seconds a command may run before it is stopped, unless the model asks for another limit (at most 600).",
    scope: Scope::Project,
    env: None,
    section: "Tools",
};

pub static ALLOWED_PATHS: Setting = Setting {
    key: "tools.allowedPaths",
    kind: Kind::StringList,
    default: "[]",
    description: "Folders the agent's tools may use besides the working directory (as --add-dir does).",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static PERMISSIONS: Setting = Setting {
    key: "permissions",
    kind: Kind::Object,
    default: r#"{"allow": [], "deny": []}"#,
    description: "Kept rules: allow lets calls run without asking, deny refuses them in every mode. A rule is a tool's name with an optional pattern: run_shell(npm test*), read_file(.env*). An allow rule passes a command only when every part of it matches and nothing else runs inside it ($(), backticks, sh -c, redirects, a lone &). Deny rules are best-effort: they look inside a command, but a command can still reach what they name another way, so the sandbox is the real boundary. A project's file may only deny.",
    scope: Scope::Project,
    env: None,
    section: "Permissions",
};

pub static TOOL_SETTINGS: Setting = Setting {
    key: "tools.settings",
    kind: Kind::Object,
    default: "{}",
    description: "Each tool's own settings, as Configure Tools keeps them: {\"run_shell\": {\"enabled\": false, \"approval\": \"ask\" or \"allow\", \"description\": \"…\", \"defaults\": {…}, \"fixed\": {…}}}. A project's file may only turn a tool off or make it ask.",
    scope: Scope::Project,
    env: None,
    section: "Tools",
};

pub static AUTO_COMMIT: Setting = Setting {
    key: "git.autoCommit",
    kind: Kind::Bool,
    default: "false",
    description: "Commit what each turn changed, in commits the model groups and writes the messages for. Off by default; /commit does it when asked.",
    scope: Scope::User,
    env: None,
    section: "Git",
};

pub static AUTO_COMMIT_REVIEW: Setting = Setting {
    key: "git.autoCommit.review",
    kind: Kind::Bool,
    default: "true",
    description: "With git.autoCommit on, the commits the model proposes after a turn are shown first, for /commit yes (or no); off: they are made at once.",
    scope: Scope::User,
    env: None,
    section: "Git",
};

pub static COMMIT_TRAILER: Setting = Setting {
    key: "git.commitTrailer",
    kind: Kind::Bool,
    default: "false",
    description: "End the commits Code Arena makes with its `Co-Authored-By` and `Code-Arena-Session` trailers. Off by default: a commit is its message alone.",
    scope: Scope::User,
    env: None,
    section: "Git",
};

pub static FORGES: Setting = Setting {
    key: "git.forges",
    kind: Kind::Object,
    default: "{}",
    description: "What runs on a host of your own that a git remote names, so that /pr knows which program to use: {\"git.example.com\": \"gitlab\", \"code.example.com\": \"github\"}. An alias of your ssh settings is given the host it stands for: {\"work\": \"github.com\"}. github.com and gitlab.com are known already.",
    scope: Scope::User,
    env: None,
    section: "Git",
};

pub static PROJECT_FOLDER: Setting = Setting {
    key: "workspace.projectFolder",
    kind: Kind::Bool,
    default: "true",
    description: "Make the project's .code-arena/ folder, with its default files, at the repository's root the first time a repository is opened (a folder that is no repository gets none). Off: it is read when it is there, never made.",
    scope: Scope::User,
    env: None,
    section: "Workspace",
};

pub static UPDATE_CHECK: Setting = Setting {
    key: "update.check",
    kind: Kind::Bool,
    default: "true",
    description: "Ask once a day whether there is a newer Code Arena: the Arena, or, when it serves no Code Arena builds (Arena 8.2 and later) or none is signed in, Code Arena's releases on github.com (see update.github). Whether what is found is also put in place by itself is update.auto's to say. Off: nothing is put in place by itself either, and no one is asked unless you click Check for Updates or Update Now (then only the Arena and its mirror of the releases, see update.arena), and github.com never.",
    scope: Scope::User,
    env: None,
    section: "Code Arena on this computer",
};

pub static UPDATE_AUTO: Setting = Setting {
    key: "update.auto",
    kind: Kind::Bool,
    default: "true",
    description: "Keep Code Arena up to date by itself, once a day, in the background. Installed by the script or from an archive: a newer release is fetched and checked, and put in place without a click when its signature is Code Arena's release key's (a build that has no such key yet fetches it, and one click installs it). Installed by Homebrew, Scoop or winget as you: their own command updates Code Arena, and nothing else. Installed by apt or dnf: this setting changes nothing in your system; the system's own automatic updates install it where they are on, and else one click asks for the administrator's password in the system's dialog. Nothing is restarted by itself: the new version is used at the next start. Never an older version or a pre-release. Off, or with update.check off: nothing is put in place without a click.",
    scope: Scope::User,
    env: None,
    section: "Code Arena on this computer",
};

pub static UPDATE_GITHUB: Setting = Setting {
    key: "update.github",
    kind: Kind::Bool,
    default: "true",
    description: "When the Arena serves no Code Arena builds (Arena 8.2 and later) or none is signed in, ask github.com once a day for Code Arena's latest release, and offer it. Its builds are not signed by your Arena: they are checked against the release's SHA256SUMS, and against Code Arena's release key when this build has one. Never asked when the Arena serves builds, when Arena's signing CA is kept beside the program, or when update.check is off. Off: github.com is never asked (see update.arena for the Arena's mirror of the releases).",
    scope: Scope::User,
    env: None,
    section: "Code Arena on this computer",
};

pub static UPDATE_ARENA: Setting = Setting {
    key: "update.arena",
    kind: Kind::Bool,
    default: "true",
    description: "When github.com cannot be asked (update.github off) or reached, ask the signed-in Arena's mirror of Code Arena's releases, when its admins keep one. Its releases must be signed with Code Arena's release key, which this Code Arena checks: without that key in this build, the mirror is never used. No Arena key is sent, and no redirect is followed. Never asked when Arena's signing CA is kept beside the program, or by the daily look with update.check off. Off: the mirror is never asked.",
    scope: Scope::User,
    env: None,
    section: "Code Arena on this computer",
};

pub static COLOR: Setting = Setting {
    key: "terminal.color",
    kind: Kind::Bool,
    default: "true",
    description: "Colours in Code Arena's terminal output (NO_COLOR, or output to a file or a pipe, turns them off too).",
    scope: Scope::User,
    env: None,
    section: "Terminal",
};

pub static MCP_SERVERS: Setting = Setting {
    key: "mcpServers",
    kind: Kind::Object,
    default: "{}",
    description: "Your own MCP servers, in the shape other agents use too: {\"name\": {\"command\": \"npx\", \"args\": [...], \"env\": {...}}} for a child process, or {\"url\": \"https://…/mcp\", \"headers\": {\"Authorization\": \"Bearer ${TOKEN}\"}}. ${NAME} is taken from the environment. \"trust\": true lets its tools run without asking, and gives what they return as it is, not marked as text from outside; \"disabled\": true keeps it without starting it. A server at a url with no Authorization header may take a sign-in: code-arena mcp login NAME (\"oauth\": {\"clientId\", \"clientSecret\", \"scopes\", \"issuer\"} when its provider gave you a client; \"oauth\": false for none).",
    scope: Scope::User,
    env: None,
    section: "MCP servers",
};

pub static ARENA_TOOLS: Setting = Setting {
    key: "mcp.arenaTools",
    kind: Kind::Bool,
    default: "true",
    description: "Arena's own tools (web search and pages, Python, pictures, speech, knowledge…), from https://DOMAIN/mcp with your key.",
    scope: Scope::User,
    env: None,
    section: "MCP servers",
};

pub static CONTEXT7: Setting = Setting {
    key: "mcp.context7",
    kind: Kind::Bool,
    default: "false",
    description: "Context7's up-to-date docs and code examples for libraries, frameworks and APIs (its tools resolve-library-id and query-docs, which run without asking), from https://mcp.context7.com/mcp. What the model looks up (library names and its questions) goes to context7.com. A key is optional (without one it is rate-limited): the CONTEXT7_API_KEY environment variable, else the system keyring's secret of service code-arena-mcp, server context7. Your own mcpServers.context7, if you have one, is used instead. Takes effect in a new session.",
    scope: Scope::User,
    env: None,
    section: "MCP servers",
};

pub static CORE_INTEL_SCOPE: Setting = Setting {
    key: "coreIntel.scope",
    kind: Kind::String,
    default: "",
    description: "The Core Intel scope this project's sessions are locked to (its key, such as product-v3.5): Arena's and Core Intel's tools answer only from it. A session whose chat in Arena is locked to a scope (its project's there, or one chosen on the web) uses that one instead. Empty: no scope.",
    scope: Scope::Project,
    env: Some("ARENA_CORE_INTEL_SCOPE"),
    section: "MCP servers",
};

pub static CORE_INTEL_TOOLS: Setting = Setting {
    key: "mcp.coreIntelTools",
    kind: Kind::Bool,
    default: "true",
    description: "Core Intel's code search tools, at the address Arena gives (else https://core-intel.DOMAIN/mcp).",
    scope: Scope::User,
    env: None,
    section: "MCP servers",
};

pub static TOOL_CHARS: Setting = Setting {
    key: "tools.onDemandChars",
    kind: Kind::Integer { min: 0, max: 10_000_000 },
    default: "6000",
    description: "Past this many characters of the servers' tool definitions, only the tools loaded go whole in each request; the others are listed for the model to load with load_tools. In a window under 40,000 tokens only the core tools go whole and all others are listed. 0 sends every tool whole always.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static TOOL_MODE: Setting = Setting {
    key: "tools.mode",
    kind: Kind::Enum(&["direct", "code", "both"]),
    default: r#""both""#,
    description: "How the model is given its tools: direct (one call at a time), code (the servers' tools as functions of a run_code program, which calls them as Python), or both. Not set: as Arena says for the model.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static EDIT_FORMAT: Setting = Setting {
    key: "tools.editFormat",
    kind: Kind::Enum(&["text", "lines", "auto"]),
    default: r#""auto""#,
    description: "How the model says where edit_file changes a file: text (the old text, written again) or lines (line numbers of the text it read, by a short tag each read then ends with, and how the first line begins). auto: as is known to be best for the model, which is text for every model until a measurement shows otherwise. Holds from the next session, or the next change of model.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static EDIT_FORMAT_BY_MODEL: Setting = Setting {
    key: "tools.editFormatByModel",
    kind: Kind::Object,
    default: "{}",
    description: "tools.editFormat for some models: a part of a model's id and its format, {\"qwen3-coder\": \"lines\"}. The longest part that is in the id counts, and goes before tools.editFormat.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static WEB_FETCH: Setting = Setting {
    key: "tools.webFetch",
    kind: Kind::Enum(&["auto", "native", "off"]),
    default: r#""auto""#,
    description: "Code Arena's own web_fetch tool (one http or https address read as text, GET only, 1 MiB by default, 15 s, no cookies, nothing on this machine or its network; it asks like a command, by the address's host). auto: offered when no server of yours (Arena's web_fetch) already has one. native: always offered. off: never. A rule web_fetch(domain:example.com) under permissions allows or refuses one site and its subdomains.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static LANGUAGE_SERVERS: Setting = Setting {
    key: "tools.languageServers",
    kind: Kind::Enum(&["auto", "off"]),
    default: r#""auto""#,
    description: "The language servers installed on this computer, for the agent in the terminal, -p and an editor over ACP: they tell compiler errors after an edit and answer code_nav and code_change. auto: one is started at the first edit of or question about a file of its language, in a folder you trust only (it runs the folder's code), two at most, in the sandbox without the network, and none when free memory is short; nothing is installed. off: none is started there. The window has servers of its own (codeArena.languageServers.*, which turn one off here too).",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static DEBUGGER: Setting = Setting {
    key: "tools.debugger",
    kind: Kind::Bool,
    default: "false",
    description: "Offer debug_test: one test or program is run under a debugger (debugpy or gdb, as installed), and a helper agent that alone holds the debugger answers a question from the values it sees, in 1,500 characters at most. It asks as a command does. Off by default: a study of large hosted models found 280,000 to 760,000 more tokens a task, and it is not tested on local models. In a window under 32,000 tokens it stays off even when this is on.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static SYNC_CHATS: Setting = Setting {
    key: "arena.syncChats",
    kind: Kind::Bool,
    default: "true",
    description: "Keep each session in step with a chat in Arena, both ways: what is said here is in the web chat (Chat, with the folder shown), and what is added there comes in at the next turn. Off: sessions stay on this machine (/sync off does it for one session).",
    scope: Scope::User,
    env: None,
    section: "Arena",
};

pub static ARENA_PROJECT: Setting = Setting {
    key: "arena.project",
    kind: Kind::String,
    default: "null",
    description: "With a Farzan (Arena) account, a session on Arena's models needs a Farzan project before anything is asked of the model or sent to Arena: the one picked for the session, else the one last picked in its folder (/projects, or the Project picker the window opens), else this one, by its id. For runs nobody watches (-p, schedules) in a folder where none was picked. A project Arena does not list among yours (deleted, mistyped, or its name given for its id) is none: Arena's models stay held, and what is wrong is said.",
    scope: Scope::User,
    env: Some("ARENA_PROJECT"),
    section: "Arena",
};

pub static PROJECT_MEMORY: Setting = Setting {
    key: "memory.project",
    kind: Kind::Bool,
    default: "true",
    description: "The project's long memory in the repository (.remember/MEMORY.md and topic files): read at each session's start and kept current by the agent with remember_project. Off: neither read nor written.",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

// --- The company's memory: what is shared with every agent in the company, and what is read of it -------------------

pub static MEMORY_COMPANY_SHARE: Setting = Setting {
    key: "memory.company.share",
    kind: Kind::Bool,
    default: "false",
    description: "Lets you share memories with the company's other people and agents (code-arena memory share ID). Off: nothing of yours is ever sent to the company's memory, and sharing is refused. Sharing also needs the company's policy to allow it (Arena says so) and the project to opt in (memory.company.project); a memory goes only when you name it, and waits for an admin's approval where the policy asks for it (see docs/company-memory.md).",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

pub static MEMORY_COMPANY_PROJECT: Setting = Setting {
    key: "memory.company.project",
    kind: Kind::Bool,
    default: "false",
    description: "This project's memories may be shared with the company (needs memory.company.share on, in your own settings). Off: none of this project's memories is shared, whatever else is on.",
    scope: Scope::Project,
    env: None,
    section: "Memory",
};

pub static MEMORY_COMPANY_READ: Setting = Setting {
    key: "memory.company.read",
    kind: Kind::Bool,
    default: "true",
    description: "Uses the company's approved memory as context (each line says who wrote it and who approved it, and Arena's request log names the ones a request used). It is read only where the company's policy allows it, and is not read without an Arena (or when Arena has no company memory yet). Off: none is fetched or given to the model.",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

pub static MEMORY_COMPANY_CHARS: Setting = Setting {
    key: "memory.company.chars",
    kind: Kind::Integer { min: 200, max: 8_000 },
    default: "1500",
    description: "The most characters of the company's approved memory the prompt carries at a session's start (whole items, the newest approved first).",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

// --- Memory v2: how much of the memory the prompt and each message may carry ---------------------------------------

pub static MEMORY_INDEX_CHARS: Setting = Setting {
    key: "memory.indexChars",
    kind: Kind::Integer { min: 1_000, max: 60_000 },
    default: "12000",
    description: "The most characters of the project's .remember/MEMORY.md (its generated index of topic files first, then its prose) the prompt carries at a session's start. A smaller window takes at most a share of itself: the lower of this and a tenth of the window.",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

pub static MEMORY_RECALL_CHARS: Setting = Setting {
    key: "memory.recallChars",
    kind: Kind::Integer { min: 200, max: 20_000 },
    default: "1500",
    description: "The most characters of remembered text that come with one message of yours. On a small window it is at most 1% of the window's characters (a 16,384-token window takes about 570), never less than 400.",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

pub static MEMORY_RECALL_COUNT: Setting = Setting {
    key: "memory.recallCount",
    kind: Kind::Integer { min: 1, max: 20 },
    default: "5",
    description: "The most memory lines that come with one message of yours (the sections of .remember/ are at most this many, up to 3).",
    scope: Scope::User,
    env: None,
    section: "Memory",
};

// --- end of Memory v2 -----------------------------------------------------------------------------------------------

pub static EDITOR_SHARE_CONTEXT: Setting = Setting {
    key: "editor.shareContext",
    kind: Kind::Bool,
    default: "true",
    description: "In an editor that drives Code Arena (the VS Code extension), each message you send carries a small note of what the editor shows: the active file, your selection and its text, that file's errors and warnings, and the names of the open files. Off: the model is sent none of it.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static WHILE_WORKING: Setting = Setting {
    key: "chat.whileWorking",
    kind: Kind::Enum(&["steer", "queue"]),
    default: r#""steer""#,
    description: "What Enter does with a message while the agent works: steer sends it into this run, which reads it at its next step; queue keeps it until the work is over and then runs it as a turn of its own, after those queued before it. The other way is one key away (Ctrl+Enter; in the terminal Ctrl+O) and has a button of its own.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static BUILTIN_SKILLS: Setting = Setting {
    key: "skills.builtIn",
    kind: Kind::Bool,
    default: "true",
    description: "The skills that come with Code Arena (code-review, debug, release-notes and the others Arena has), read after yours, the project's and Arena's, which win by name. Off: none of them.",
    scope: Scope::User,
    env: None,
    section: "Skills",
};

// Skills' note (v2.3).
pub static SKILLS_LIST_CHARS: Setting = Setting {
    key: "skills.listChars",
    kind: Kind::Integer { min: 0, max: 200_000 },
    default: "0",
    description: "The most characters of the skills' note the model reads in every request. 0 is automatic: the lower of 8,000 and 4% of the model's window (not below 1,500). Over the limit the lines of Arena's skills go first, then the plugins', then yours, the project's last, and the note says how many are left out (the model finds them with skill and query). The built-in skills' names are always kept.",
    scope: Scope::User,
    env: None,
    section: "Skills",
};

pub static PLAN_SECOND_READING: Setting = Setting {
    key: "plan.secondReading",
    kind: Kind::Bool,
    default: "true",
    description: "A plan the agent proposes in plan mode is read again with fresh eyes before your review (one more request to the model): what is missing, risky, unchecked or in the wrong order, and the agent changes the plan where the notes hold.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static QUESTIONS: Setting = Setting {
    key: "agent.questions",
    kind: Kind::Bool,
    default: "true",
    description: "The agent may ask you a question with options to pick from (the ask_person tool) when a decision is yours. You can always answer in your own words, or skip it. It never asks while a goal is worked on, nor where nobody can answer. Off: the tool is not offered. Read when a session starts.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

// The backlog (the `backlog` tool): a task list kept with the project, shared with sub-agents.
pub static BACKLOG_ENABLED: Setting = Setting {
    key: "backlog.enabled",
    kind: Kind::Bool,
    default: "true",
    description: "The backlog tool: a longer task list than the plan, kept in .code-arena/backlog, there after a restart and shared with sub-agents. Off: the tool is not offered, and nothing is kept or reminded of.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

// ---- The plan as a file (2.3) ----

pub static PLAN_FILE: Setting = Setting {
    key: "plan.file",
    kind: Kind::Bool,
    default: "true",
    description: "The agent's plan is kept as a file in the project, .code-arena/plans/NAME.md (made when there is a plan to write), after each change: you can read it, edit it (/plan edit, then /plan reload; or just edit it before you approve the plan) and commit it. What you change is applied as your own change; the review stays as it is until you approve. false: no file is written.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static BACKLOG_LIST: Setting = Setting {
    key: "backlog.list",
    kind: Kind::String,
    default: "\"\"",
    description: "The name of the backlog's list (the file .code-arena/backlog/NAME.json). Empty: the session's own, found again when the session is resumed. The same name in several sessions shares one list.",
    scope: Scope::Project,
    env: Some("CODE_ARENA_BACKLOG"),
    section: "Agent",
};

pub static HOOKS: Setting = Setting {
    key: "hooks",
    kind: Kind::Object,
    default: "{}",
    description: "Commands run at the agent's moments, in the common shape: {\"PreToolUse\": [{\"matcher\": \"run_shell|Bash\", \"hooks\": [{\"type\": \"command\", \"command\": \"...\", \"timeout\": 60}]}]}. The moments: SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, Notification, Stop, SubagentStop, PreCompact, PreCommit. Each gets the moment as JSON on stdin; exit code 2 blocks whatever it printed (its stderr says why), or it answers JSON. Of several hooks' permissionDecision, deny wins over ask, and ask over allow. With \"args\" (an array of strings) the command is a program run with them and no shell. A PreToolUse, UserPromptSubmit or PreCommit hook that does not answer (past its \"timeout\", killed, not started, or printing more than 1 MiB) blocks what it guards unless it says \"onFailure\": \"continue\"; elsewhere it is only said. \"onFailure\": \"block\" (or \"failClosed\": true) blocks on any failure, an exit code other than 0 and 2 too. The model reads 10,000 characters of a hook's words at most (a PostToolUse hook's: within the result's budget, the rest by a handle). A project's hooks (.code-arena/settings.json, and the settings.json of the agents compat.agents names) run only once you trust them (/hooks trust).",
    scope: Scope::User,
    env: None,
    section: "Hooks",
};

pub static COLOR_THEME: Setting = Setting {
    key: "workbench.colorTheme",
    kind: Kind::String,
    default: "\"\"",
    description: "The IDE's colour theme, by name or id: Code Arena, Sakura, Midnight, Copper, Forest, Ocean or Lavender (each Dark or Light), Dark Modern, Light Modern, Dark+, Light+, Dark High Contrast, Light High Contrast, Monokai, Monokai Light, Solarized Dark, Solarized Light, One Dark Pro, One Light, Dracula, Alucard, GitHub Dark, GitHub Light, Nord, Nord Light, Dark (Visual Studio), Light (Visual Studio), or one of yours (a VS Code theme's JSON, or a VS Code theme extension's folder, in themes/ in the config folder, ~/.code-arena/themes or the project's .code-arena/themes). Empty: Dark Modern or Light Modern, as the system is dark or light; a name none has, the nearest (VS Code's and older names read as these). Not used while \"window.autoDetectColorScheme\" is on.",
    scope: Scope::User,
    env: None,
    section: "Appearance",
};

pub static COMPAT_AGENTS: Setting = Setting {
    key: "compat.agents",
    kind: Kind::StringList,
    default: "[]",
    description: "Other agents whose files Code Arena reads too, by name (none by default). For an agent named NAME: its folders .NAME/ in the project and the home (commands, skills, sub-agents, output styles, and its settings.json's hooks and status line), its instructions NAME.md, its plugins' .NAME-plugin/ manifests, and the variables ${NAME_PLUGIN_ROOT} and NAME_PROJECT_DIR. A project's settings may name agents for the project's own files; the hooks and status line in your home folder run only for the agents your own settings name.",
    scope: Scope::Project,
    env: None,
    section: "Compatibility",
};

pub static OUTPUT_STYLE: Setting = Setting {
    key: "outputStyle",
    kind: Kind::String,
    default: "\"default\"",
    description: "How the agent talks: default, explanatory (explains the codebase's choices as it goes), learning (leaves small pieces for you to write), or one of output-styles/NAME.md (the project's, yours, a plugin's). /output-style lists them.",
    scope: Scope::Project,
    env: None,
    section: "Output",
};

pub static STATUS_LINE: Setting = Setting {
    key: "statusLine",
    kind: Kind::Object,
    default: "{}",
    description: "A line of your own above the prompt, in the common shape: {\"type\": \"command\", \"command\": \"~/.code-arena/statusline.sh\"}. The command gets the session as JSON on stdin (model, workspace, cost, output style, mode, context) and its first line is shown, drawn again after each turn. When this is not set, the statusLine of an agent your own compat.agents names (~/.NAME/settings.json) is used.",
    scope: Scope::User,
    env: None,
    section: "Output",
};

pub static PLUGINS: Setting = Setting {
    key: "plugins.enabled",
    kind: Kind::StringList,
    default: "[]",
    description: "The plugins in use, by name (code-arena plugin list shows those installed): their commands, sub-agents, skills, hooks and MCP servers. Yours alone: a project's settings cannot enable a plugin (what one asks for is said, for you to enable yourself), and a plugin is named by its manifest as the agents your own compat.agents names read it.",
    scope: Scope::User,
    env: None,
    section: "Plugins",
};

pub static REMOTE_SEND_KEY: Setting = Setting {
    key: "remote.sendKey",
    kind: Kind::StringList,
    default: "[]",
    description: "The SSH hosts (as you connect to them: a Host of ~/.ssh/config, or user@host[:port]) this computer's Arena key is sent to when a window connects, over the SSH link only and kept in the host's memory for that run. Any other host has its models asked through this computer, or by its own login where it has one. Model for This Host in the window chooses for one host, and wins over this list. Only list hosts you alone use.",
    scope: Scope::User,
    env: None,
    section: "Remote",
};

pub static REMOTE_KEEP_AFTER_DROP: Setting = Setting {
    key: "remote.keepAfterDrop",
    kind: Kind::Integer { min: 0, max: 1440 },
    default: "60",
    description: "How many minutes a session on an SSH host goes on when the connection to its window drops: the task works on there, unattended and at its usual cost in tokens (while its models are asked through your computer it waits for the window at the next question), and the same window takes it up where it is once it connects again. It ends sooner when nothing is left to do. 0 ends the session and its turn as the connection drops. Read from the host's own settings (not the project's) as a window connects; Linux and macOS hosts only.",
    scope: Scope::User,
    env: None,
    section: "Remote",
};

pub static ROUTES: Setting = Setting {
    key: "agent.routes",
    kind: Kind::Object,
    default: "{}",
    description: "Which model answers a kind of request, how much it thinks, and what is asked when it fails: {\"followup\": {\"thinking\": \"off\"}, \"summary\": {\"model\": \"small\", \"thinking\": \"off\", \"fallback\": [\"big\"]}}. The kinds: turn (a step's first request), followup (a step after tool results), wrapup, summary, second-reading, memory, commits (also a pull request's text), inline (Ctrl+I in the window's editor), review (a review's reader and its checker, and the verify sub-agent), plan (the session's own steps in plan mode), subagent (a helper whose definition names no model), quick (the PET's quick chat). A kind with no route is asked as the session has it; one this version does not know is passed over alone and said (before 2.5 it put every route aside). A thinking level other than the session's changes what the model's template is told, so the server reads the whole prompt again; \"off\" is expected not to, on Arena's gateway (the same request shape as the 1.2 skip-thinking path; not measured live in 1.4.0). /route shows and changes them for one session.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static PRICES: Setting = Setting {
    key: "models.prices",
    kind: Kind::Object,
    default: "{}",
    description: "What the models cost, by you: {\"currency\": \"$\", \"models\": {\"hosted:big\": {\"input\": 1.25, \"cached\": 0.125, \"output\": 10}, \"local:*\": {\"input\": 0, \"output\": 0}}}. Prices are per million tokens, by the model's name as the model list has it, with a * at its end for every name that starts so (the longest that fits counts); cached is input read from the provider's cache, as input where it is left out; 0 is a price. The currency is a label only, one for all: nothing is converted. Code Arena knows no price by itself: with none here no cost is shown, and a cost limit (-p --max-cost, /goal --cost) refuses to start.",
    // A project's file must not say what the person's own account pays, nor lift a limit with a price of zero.
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static REVIEW_AFTER_TURN: Setting = Setting {
    key: "review.afterTurn",
    kind: Kind::Bool,
    default: "false",
    description: "After a turn whose tools changed files, what it changed is read by the reviewer of /review (two passes, reading only) and what it finds is shown to you, once a turn. It is part of the turn: Stop ends it, its tokens are the turn's, and a review that fails leaves the turn as it was. Never in a sub-agent; in -p too. The review route of agent.routes says which model reads.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static REVIEW_HAND_BACK: Setting = Setting {
    key: "review.handBack",
    kind: Kind::Bool,
    default: "false",
    description: "With review.afterTurn: what the review finds is also given back to the agent, once a turn, to fix what holds. What it changes then is not reviewed again. Without review.afterTurn it does nothing.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static OUTAGE_WAIT: Setting = Setting {
    key: "agent.outageWait",
    kind: Kind::Integer { min: 0, max: 86_400 },
    default: "3600",
    description: "Seconds a run that goes on (-p, a loop, a schedule, a chat, the IDE; a chat only with agent.persistence on) waits, for one request, for a gateway that is away, limited or overloaded (a connection refused, 408, 429, 500, 502, 503, 504, 529) before it gives up; the wait starts again at each request that gets through (default one hour). 0: a few tries over about a minute.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static STALL_TIMEOUT: Setting = Setting {
    key: "agent.stallTimeout",
    kind: Kind::Integer { min: 30, max: 86_400 },
    default: "900",
    description: "Seconds a model's server may send nothing, before its first byte or between two, until the request is given up (default 15 minutes). An answer part already shown is kept and the model asked to carry on; with nothing shown, a run that goes on asks again.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static PERSISTENCE: Setting = Setting {
    key: "agent.persistence",
    kind: Kind::Bool,
    default: "true",
    description: "Whether a turn that ends with words while the plan has steps open (and the turn worked on the plan), or while its last words say it goes on (\"next I will ...\", \"shall I continue?\"), is sent back to work: at most 5 times in a row with no tool call, then the model starts afresh and goes on, in a chat as in -p; a provider that stays away is waited for. A question to the person in a chat is not sent back (the turn waits for their answer). false: a turn ends at the model's first answer with no tool call, as before 2.1.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static SERVER_WAIT: Setting = Setting {
    key: "mcp.startWait",
    kind: Kind::Integer { min: 0, max: 120 },
    default: "3",
    description: "Seconds a conversation waits at its start for the MCP servers (-p waits up to 25); a server that answers later joins when it does.",
    scope: Scope::User,
    env: None,
    section: "MCP servers",
};

pub static COMPACT_AT: Setting = Setting {
    key: "agent.compactAt",
    kind: Kind::Integer { min: 0, max: 95 },
    default: "80",
    description: "When the next request would pass this share of the model's window (percent, 20 to 95), the older part of the conversation is summarized. 0: only when a request would not fit.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static COMPACT_TARGET: Setting = Setting {
    key: "agent.compactTarget",
    kind: Kind::Integer { min: 5, max: 85 },
    default: "25",
    description: "What a compaction keeps whole: the recent part of the conversation, up to this share of the window (percent).",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static CLEAR_AT: Setting = Setting {
    key: "agent.clearAt",
    kind: Kind::Integer { min: 20, max: 95 },
    default: "85",
    description: "How far a turn's older tool results are cleared when the conversation is to be summarized: until the next request is under this share of where it would be (percent). Lower than 85 they are also cleared as soon as a request is over that share, before anything is summarized. What is cleared can be read again by its handle.",
    scope: Scope::User,
    env: None,
    section: "Agent",
};

pub static VERIFY_COMMAND: Setting = Setting {
    key: "verify.command",
    kind: Kind::String,
    default: "",
    description: "The command that checks the project, in the place of the one its files call for (Cargo, npm, Go, pytest or unittest, .NET, Maven, Gradle): the model is asked to run it at the end of a turn that changed code no check passed after. A project's own value counts only in a trusted folder. Empty: by its files.",
    scope: Scope::Project,
    env: None,
    section: "Agent",
};

pub static SANDBOX: Setting = Setting {
    key: "tools.sandbox",
    kind: Kind::Enum(&["auto", "on", "off"]),
    default: r#""auto""#,
    description: "The agent's commands in a sandbox (bubblewrap on Linux, sandbox-exec on macOS): they read everything but what holds secrets, and write only in the working folders, the build caches and a /tmp of their own. auto: when the system has one (else they run as you, and the session says why); on: refuse to start without one; off: run as you.",
    scope: Scope::User,
    env: None,
    section: "Sandbox",
};

pub static SANDBOX_NETWORK: Setting = Setting {
    key: "tools.sandboxNetwork",
    kind: Kind::Bool,
    default: "true",
    description: "Whether commands in the sandbox may reach the network.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

pub static SANDBOX_HOSTS: Setting = Setting {
    key: "tools.sandboxHosts",
    kind: Kind::StringList,
    default: "[]",
    description: "The only hosts commands in the sandbox may reach, over HTTP and HTTPS through a small proxy of Code Arena's: example.com, *.example.com (every name under it), example.com:8443, or an address or network such as 10.1.0.0/16 (private addresses are refused unless listed as such). Empty: no such limit. none: no host at all. It needs the sandbox (Linux, macOS); on Windows it has no effect. A project's settings may only narrow it.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

pub static SANDBOX_WRITABLE: Setting = Setting {
    key: "tools.sandboxWritable",
    kind: Kind::StringList,
    default: "[]",
    description: "More folders commands in the sandbox may write (whole paths).",
    scope: Scope::User,
    env: None,
    section: "Sandbox",
};

pub static HIDE_SECRETS: Setting = Setting {
    key: "tools.hideSecrets",
    kind: Kind::Bool,
    default: "true",
    description: "Private keys and tokens of a known shape in what commands, searches, servers, web pages and run_code give are replaced by a short marker before the model reads it or the session keeps it. A file read with read_file is never altered: you are told when it holds one.",
    scope: Scope::User,
    env: None,
    section: "Tools",
};

pub static CODE_SAFE: Setting = Setting {
    key: "tools.codeSafe",
    kind: Kind::Bool,
    default: "true",
    description: "run_code runs Python in safe mode unless a call asks for a full run: no network, writes only in the session's scratch folder, reads the project but none of your secrets, no tools from the program, and the limits below. On Linux it needs bubblewrap, and runs unasked in auto-edit and plan mode; on macOS (sandbox-exec, not yet tried against attacks) and on Windows (only limited: memory, CPU time, processes; not isolated) a safe run asks as a full run does. A full run asks first, as a command does.",
    scope: Scope::User,
    env: None,
    section: "Sandbox",
};

pub static CODE_MEMORY_MB: Setting = Setting {
    key: "tools.codeMemoryMb",
    kind: Kind::Integer { min: 64, max: 1024 },
    default: "1024",
    description: "A safe run's memory (each process's address space on Linux, the whole job's on Windows; macOS does not hold a program to it), in MiB. It can only be lowered: a project's settings may lower it further, never raise it.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

pub static CODE_CPU_SECONDS: Setting = Setting {
    key: "tools.codeCpuSeconds",
    kind: Kind::Integer { min: 1, max: 120 },
    default: "120",
    description: "A safe run's CPU time, in seconds: each interpreter's (on Windows its whole job's), over the calls it serves; a new one starts after. It can only be lowered: a project's settings may lower it further, never raise it.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

pub static CODE_FILE_MB: Setting = Setting {
    key: "tools.codeFileMb",
    kind: Kind::Integer { min: 1, max: 100 },
    default: "100",
    description: "The largest file a safe run may write, in MiB (not held on Windows). It can only be lowered: a project's settings may lower it further, never raise it.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

pub static CODE_PROCESSES: Setting = Setting {
    key: "tools.codeProcesses",
    kind: Kind::Integer { min: 4, max: 64 },
    default: "64",
    description: "The processes a safe run may run at once. It can only be lowered: a project's settings may lower it further, never raise it.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

pub static CODE_OPEN_FILES: Setting = Setting {
    key: "tools.codeOpenFiles",
    kind: Kind::Integer { min: 16, max: 256 },
    default: "256",
    description: "The files a safe run may hold open at once (not held on Windows). It can only be lowered: a project's settings may lower it further, never raise it.",
    scope: Scope::Project,
    env: None,
    section: "Sandbox",
};

/// A safe run's limits: each only ever lowered, by any layer of the settings.
pub static CODE_LIMITS: &[&Setting] =
    &[&CODE_MEMORY_MB, &CODE_CPU_SECONDS, &CODE_FILE_MB, &CODE_PROCESSES, &CODE_OPEN_FILES];

// The browser the agent opens and drives (`ca_tools::browser`). The person's own: a project's file could otherwise
// choose the program that runs, or its flags.

pub static BROWSER_ENABLED: Setting = Setting {
    key: "browser.enabled",
    kind: Kind::Bool,
    default: "true",
    description: "Whether the agent has the browser tools (browser_open, browser_snapshot, browser_click...) when a Chrome, Chromium, Edge or Brave is installed. The browser is Code Arena's own: a profile of its own for each folder, signed out, never yours. Turned off, a running browser is closed at once and the tools refuse; a session begun while it was off (or before a Chrome was installed) has the tools from the next session.",
    scope: Scope::User,
    env: None,
    section: "Browser",
};

pub static BROWSER_EXECUTABLE: Setting = Setting {
    key: "browser.executable",
    kind: Kind::String,
    default: "null",
    description: "The browser to start (a path, or a name on PATH). Empty: the first of Google Chrome, Chromium, Edge and Brave found. Also the browser the IDE opens its page in, and the one diagrams are drawn with.",
    scope: Scope::User,
    env: None,
    section: "Browser",
};

pub static BROWSER_HEADLESS: Setting = Setting {
    key: "browser.headless",
    kind: Kind::Bool,
    default: "true",
    description: "Whether the browser runs without a window of its own: the IDE's Browser view shows its page. Off: it opens a window you can watch and use (from the next time it starts).",
    scope: Scope::User,
    env: None,
    section: "Browser",
};

pub static BROWSER_ARGS: Setting = Setting {
    key: "browser.args",
    kind: Kind::StringList,
    default: "[]",
    description: "More flags the browser is started with, after Code Arena's own (--no-sandbox in a container without one, say).",
    scope: Scope::User,
    env: None,
    section: "Browser",
};

// The apps of providers that can be a chat's source (`ca_agent::apps`). The person's own: a project's file must not
// start a program that holds the person's sign-in.

pub static APPS_ENABLED: Setting = Setting {
    key: "apps.enabled",
    kind: Kind::StringList,
    default: "[]",
    description: "The provider apps a chat may use as its source, with the sign-in you made inside each: \"copilot\" (GitHub Copilot CLI), \"claude-code\" (Claude Code), \"codex\" (Codex CLI). Choose one as the model (copilot, codex:MODEL...). Code Arena starts the app you installed, shows what it does and puts each of its asks to you; it never sees or keeps the app's sign-in. Each provider's own terms apply to your account. Off for all by default; on this machine only, never in a session shared with Arena's web.",
    scope: Scope::User,
    env: None,
    section: "Apps",
};

pub static APPS_ACP: Setting = Setting {
    key: "apps.acp",
    kind: Kind::Object,
    default: "{}",
    description: "Programs of your own that speak the Agent Client Protocol, each by a name a sub-agent's file can use (app: NAME): {\"NAME\": {\"command\": \"/whole/path or a name on PATH\", \"args\": [\"--acp\"], \"folders\": [\"~/.NAME\"]}}. folders: where it keeps its settings and sign-in, which it may see and write in the sandbox. Such a program is started for one task and works in a git worktree of its own. A project's settings cannot name one. None is checked by Code Arena: see docs/outside-agents.md.",
    scope: Scope::User,
    env: None,
    section: "Apps",
};

pub static APPS_TASK_MINUTES: Setting = Setting {
    key: "apps.taskMinutes",
    kind: Kind::Integer { min: 1, max: 1440 },
    default: "20",
    description: "How many minutes a program may work on one task a sub-agent's file hands it (app: NAME); then it is ended, and what it changed is kept apart. The time a question waits for you is not counted. The file may give less (minutes: N), never more.",
    scope: Scope::User,
    env: None,
    section: "Apps",
};

pub static APPS_SANDBOX: Setting = Setting {
    key: "apps.sandbox",
    kind: Kind::Bool,
    default: "true",
    description: "Whether a program that does a sub-agent's task (app: NAME) runs in the sandbox the agent's commands run in. Where there is none (Windows, tools.sandbox off) it does not start. Off: it runs as you, and can read and write what you can; for where there is no sandbox, or a program that cannot sign in or run its commands in one. A chat whose model is an app is not held by this.",
    scope: Scope::User,
    env: None,
    section: "Apps",
};

// The notices that a run waits, ended or failed (`push`). The person's own: a project's file must not choose where word
// of the person's work is sent.

pub static NOTIFY_PUSH: Setting = Setting {
    key: "notify.push",
    kind: Kind::Object,
    default: "{}",
    description: "Where a notice is pushed when a run waits for you, ends or fails, on an ntfy-style server: {\"url\": \"https://ntfy.example.com/YOUR-TOPIC\", \"token\": \"keyring\" or \"${NAME}\", \"privateHost\": \"ntfy.lan\"}. Empty: nothing is pushed. The address works as a password (who knows the topic reads it): it is never shown, and may be a ${NAME} too. The token, for a server that asks for one, is kept with code-arena notify token, or named as a variable. privateHost lets the one host of that name be on this machine or its network. The notice says what happened, the folder's name and how long it took, nothing else. code-arena notify test sends one.",
    scope: Scope::User,
    env: None,
    section: "Notices",
};

// The backup made by itself. The person's own: a project's file must not say where the person's conversations are copied.

pub static BACKUP_FOLDER: Setting = Setting {
    key: "backup.folder",
    kind: Kind::String,
    default: "\"\"",
    description: "The folder a backup is made to by itself (code-arena backup --to FOLDER sets it, and marks the folder as meant for it): best on another drive. Empty: none is made. The newest five of this computer are kept. Your conversations are in it and may hold secrets, keys are left out: choose no folder that others can read. It is made by a chat or a window that is open, and by code-arena schedule install's timer.",
    scope: Scope::User,
    env: None,
    section: "Backup",
};

pub static BACKUP_EVERY_DAYS: Setting = Setting {
    key: "backup.everyDays",
    kind: Kind::Integer { min: 1, max: 90 },
    default: "7",
    description: "How many days lie between two backups made by themselves (backup.folder).",
    scope: Scope::User,
    env: None,
    section: "Backup",
};

pub static OTLP: Setting = Setting {
    key: "telemetry.otlp",
    kind: Kind::Object,
    default: "{}",
    description: "A collector of your own that is sent numbers about your turns as OpenTelemetry metrics (OTLP over HTTP with JSON): {\"url\": \"http://localhost:4318\", \"headers\": {\"x-key\": \"${NAME}\"}}. Empty: nothing is sent. Turns, their time and tokens, tool calls and their time, with the model's and the tool's name; never a prompt, an answer, a command, a path, a folder's or an account's name, or an error's text. Read from your own settings file only, when Code Arena starts. See docs/telemetry.md.",
    scope: Scope::User,
    env: None,
    section: "Numbers sent",
};

pub static NOTIFY_DESKTOP: Setting = Setting {
    key: "notify.desktop",
    kind: Kind::Bool,
    default: "false",
    description: "In the terminal's chat: a notice on the desktop when a turn waits for you, ends or fails while you seem away, through the terminal where it can say one, else through the system's (notify-send, osascript, PowerShell). The window has its own: codeArena.desktopNotifications.",
    scope: Scope::User,
    env: None,
    section: "Notices",
};

pub static NOTIFY_AFTER: Setting = Setting {
    key: "notify.afterSeconds",
    kind: Kind::Integer { min: 0, max: 86_400 },
    default: "60",
    description: "The seconds a run has to have taken before a notice of it is sent (notify.push, notify.desktop).",
    scope: Scope::User,
    env: None,
    section: "Notices",
};

pub static NOTIFY_PER_HOUR: Setting = Setting {
    key: "notify.perHour",
    kind: Kind::Integer { min: 1, max: 1000 },
    default: "20",
    description: "The most notices sent in an hour, of every Code Arena on this computer together; those past it are left out.",
    scope: Scope::User,
    env: None,
    section: "Notices",
};

/// Every setting, in the Settings editor's order.
pub static ALL: &[&Setting] = &[
    &MODEL,
    &MODE,
    &THINKING,
    &TEAM_MODE,
    &TEAM_AGENTS,
    &CONTEXT,
    &COMPACT_AT,
    &COMPACT_TARGET,
    &CLEAR_AT,
    &VERIFY_COMMAND,
    &ROUTES,
    &PRICES,
    &OUTAGE_WAIT,
    &STALL_TIMEOUT,
    &PERSISTENCE,
    &SHELL,
    &SHELL_TIMEOUT,
    &ALLOWED_PATHS,
    &PERMISSIONS,
    &AUTO_COMMIT,
    &AUTO_COMMIT_REVIEW,
    &COMMIT_TRAILER,
    &FORGES,
    &PROJECT_FOLDER,
    &UPDATE_CHECK,
    &UPDATE_AUTO,
    &UPDATE_GITHUB,
    &UPDATE_ARENA,
    &COLOR,
    &MCP_SERVERS,
    &TOOL_SETTINGS,
    &ARENA_TOOLS,
    &CORE_INTEL_TOOLS,
    &CONTEXT7,
    &CORE_INTEL_SCOPE,
    &TOOL_CHARS,
    &TOOL_MODE,
    &EDIT_FORMAT,
    &EDIT_FORMAT_BY_MODEL,
    &WEB_FETCH,
    &LANGUAGE_SERVERS,
    &DEBUGGER,
    &SERVER_WAIT,
    &SYNC_CHATS,
    &ARENA_PROJECT,
    &PROJECT_MEMORY,
    &MEMORY_INDEX_CHARS,
    &MEMORY_RECALL_CHARS,
    &MEMORY_RECALL_COUNT,
    &MEMORY_COMPANY_SHARE,
    &MEMORY_COMPANY_PROJECT,
    &MEMORY_COMPANY_READ,
    &MEMORY_COMPANY_CHARS,
    &EDITOR_SHARE_CONTEXT,
    &WHILE_WORKING,
    &BUILTIN_SKILLS,
    &SKILLS_LIST_CHARS,
    &PLAN_SECOND_READING,
    &REVIEW_AFTER_TURN,
    &REVIEW_HAND_BACK,
    &QUESTIONS,
    &BACKLOG_ENABLED,
    &BACKLOG_LIST,
    &PLAN_FILE,
    &HOOKS,
    &PLUGINS,
    &REMOTE_SEND_KEY,
    &REMOTE_KEEP_AFTER_DROP,
    &OUTPUT_STYLE,
    &COMPAT_AGENTS,
    &COLOR_THEME,
    &STATUS_LINE,
    &SANDBOX,
    &SANDBOX_NETWORK,
    &SANDBOX_HOSTS,
    &SANDBOX_WRITABLE,
    &HIDE_SECRETS,
    &CODE_SAFE,
    &CODE_MEMORY_MB,
    &CODE_CPU_SECONDS,
    &CODE_FILE_MB,
    &CODE_PROCESSES,
    &CODE_OPEN_FILES,
    &BROWSER_ENABLED,
    &BROWSER_EXECUTABLE,
    &BROWSER_HEADLESS,
    &BROWSER_ARGS,
    &APPS_ENABLED,
    &APPS_ACP,
    &APPS_TASK_MINUTES,
    &APPS_SANDBOX,
    &BACKUP_FOLDER,
    &BACKUP_EVERY_DAYS,
    &NOTIFY_PUSH,
    &NOTIFY_DESKTOP,
    &NOTIFY_AFTER,
    &NOTIFY_PER_HOUR,
    &OTLP,
];

/// A setting by its key: one of [`ALL`], or one of the IDE's own ([`crate::ide_schema::ALL`]).
pub fn find(key: &str) -> Option<&'static Setting> {
    ALL.iter().chain(crate::ide_schema::ALL).copied().find(|s| s.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique_and_defaults_fit() {
        let mut seen = HashSet::new();
        for s in ALL.iter().chain(crate::ide_schema::ALL) {
            assert!(seen.insert(s.key), "{} twice", s.key);
            assert!(s.accepts(&s.default_value()), "{}'s default is not of its kind", s.key);
            assert!(!s.description.is_empty(), "{} says nothing", s.key);
        }
    }

    #[test]
    fn web_fetch_is_auto_by_default_and_takes_three_words() {
        assert_eq!(WEB_FETCH.key, "tools.webFetch");
        assert_eq!(WEB_FETCH.default_value(), Value::from("auto"));
        for w in ["auto", "native", "off"] {
            assert_eq!(WEB_FETCH.parse_env(w), Some(Value::from(w)));
        }
        assert_eq!(WEB_FETCH.parse_env("always"), None);
    }

    #[test]
    fn auto_commit_is_off_by_default() {
        assert_eq!(AUTO_COMMIT.default_value(), Value::Bool(false));
        assert_eq!(COMMIT_TRAILER.default_value(), Value::Bool(false));
    }

    #[test]
    fn env_text_is_typed() {
        assert_eq!(MODE.parse_env("plan"), Some(Value::from("plan")));
        assert_eq!(MODE.parse_env("reckless"), None);
        assert_eq!(SHELL_TIMEOUT.parse_env("30"), Some(Value::from(30)));
        assert_eq!(SHELL_TIMEOUT.parse_env("9000"), None);
        assert_eq!(AUTO_COMMIT.parse_env("on"), Some(Value::Bool(true)));
    }
}
