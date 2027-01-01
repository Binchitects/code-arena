//! Commands, skills and sub-agents written as Markdown files: the project's (`.code-arena/`, `.arena/`, and other
//! agents' folders when the person names them in `compat.agents`) and the person's (the config folder, `~/.code-arena`,
//! the named agents' home folders). The project's win over the person's of the same name. Read again at each turn, so
//! one added or changed works from the next message.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

/// The label of the built-in skills' folder.
pub(crate) const BUILT_IN: &str = "built in";

/// Whose a file is, as `/commands` and `/skills` say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub label: String,
    pub dir: PathBuf,
}

/// The folders read, best first: the project's, yours, then (with `data_dir`) Arena's skills as it last gave them and
/// the built-in ones, so a skill of the project's or yours wins by name.
pub fn sources(
    repo_root: &Path,
    config_dir: &Path,
    home: Option<&Path>,
    data_dir: Option<&Path>,
    agents: &ca_core::compat::Agents,
) -> Vec<Source> {
    let mut s = Vec::new();
    let others = agents.folders();
    for name in [".code-arena", ".arena"].into_iter().chain(others.iter().map(String::as_str)) {
        s.push(Source { label: format!("this project ({name})"), dir: repo_root.join(name) });
    }
    s.push(Source { label: "yours".into(), dir: config_dir.to_path_buf() });
    if let Some(h) = home {
        s.push(Source { label: "yours (~/.code-arena)".into(), dir: h.join(".code-arena") });
        for name in &others {
            s.push(Source { label: format!("yours (~/{name})"), dir: h.join(name) });
        }
    }
    if let Some(d) = data_dir {
        s.push(Source { label: "Arena's".into(), dir: arena_dir(d) });
        s.push(Source { label: BUILT_IN.into(), dir: builtin_dir(d) });
    }
    s
}

/// Where Arena's skills are kept, as it last gave them (`skills/NAME/…` inside).
pub fn arena_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("arena-skills")
}

/// Where the built-in skills are written at each start.
pub fn builtin_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("builtin-skills")
}

/// A skill's name as a folder may be called: letters, digits, `-` and `_`, from a letter or digit.
pub fn good_skill_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Writes the built-in skills (but those `off`: an Arena admin turned them off), and takes away the folders of those
/// no longer built in or turned off; `on` false (`skills.builtIn` off) writes none.
pub fn keep_builtin(data_dir: &Path, off: &[String], on: bool) -> std::io::Result<()> {
    let root = builtin_dir(data_dir).join("skills");
    std::fs::create_dir_all(&root)?;
    for (name, text) in crate::builtin_skills::ALL {
        if !on || off.iter().any(|o| o == name) {
            continue;
        }
        let file = root.join(name).join("SKILL.md");
        if std::fs::read_to_string(&file).ok().as_deref() != Some(*text) {
            std::fs::create_dir_all(root.join(name))?;
            std::fs::write(&file, text)?;
        }
    }
    for e in std::fs::read_dir(&root)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let built_in = crate::builtin_skills::ALL.iter().any(|(n, _)| *n == name);
        if !on || !built_in || off.contains(&name) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    Ok(())
}

/// Writes Arena's skills as it gave them (each its folder of files), replacing what was kept; a file outside its
/// skill's folder, or a name a folder may not have, is left out. Gives what was left out.
pub fn keep_arena(data_dir: &Path, skills: &[(String, BTreeMap<String, String>)]) -> std::io::Result<Vec<String>> {
    let root = arena_dir(data_dir);
    let staging = data_dir.join("arena-skills.new");
    let _ = std::fs::remove_dir_all(&staging);
    let mut problems = Vec::new();
    for (name, files) in skills {
        if !good_skill_name(name) {
            problems.push(format!("Arena's skill \"{name}\" has a name Code Arena does not take: left out."));
            continue;
        }
        let folder = staging.join("skills").join(name);
        for (path, text) in files {
            let parts: Vec<&str> = path.split(['/', '\\']).collect();
            if path.is_empty()
                || Path::new(path).is_absolute()
                || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..")
            {
                problems.push(format!("The skill {name}'s file {path} is outside its folder: left out."));
                continue;
            }
            let full = folder.join(path);
            if let Some(d) = full.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(full, text)?;
        }
    }
    std::fs::create_dir_all(&staging)?;
    let _ = std::fs::remove_dir_all(&root);
    std::fs::rename(&staging, &root)?;
    Ok(problems)
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// A value that only says a block follows (`|`, `>`, with `-`, `+` or a digit): whether it is a folded one.
fn block_marker(v: &str) -> Option<bool> {
    let mut c = v.chars();
    let folded = match c.next()? {
        '>' => true,
        '|' => false,
        _ => return None,
    };
    c.all(|c| c == '-' || c == '+' || c.is_ascii_digit()).then_some(folded)
}

/// The block under a key at `under`: its lines without their indent, folded ones joined by spaces (a blank line
/// ends a paragraph).
fn block(lines: &[&str], at: &mut usize, under: usize, folded: bool) -> String {
    let mut out = String::new();
    while let Some(line) = lines.get(*at).filter(|l| l.trim().is_empty() || indent(l) > under) {
        *at += 1;
        let line = line.trim();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push(if folded && !line.is_empty() { ' ' } else { '\n' });
        }
        out.push_str(line);
    }
    out.trim_end().to_string()
}

/// A file's front matter (`---` lines) as keys, and the text after it.
pub fn front_matter(text: &str) -> (BTreeMap<String, String>, String) {
    let mut map = BTreeMap::new();
    let t = text.trim_start_matches('\u{feff}');
    let Some(rest) = t.strip_prefix("---") else { return (map, t.to_string()) };
    let rest = rest.trim_start_matches(['\r', '\n']);
    let Some(end) = rest.find("\n---") else { return (map, t.to_string()) };
    let head = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(|c: char| c != '\n').trim_start_matches('\n');
    let mut last_key: Option<String> = None;
    let lines: Vec<&str> = head.lines().collect();
    let mut at = 0;
    while let Some(&line) = lines.get(at) {
        at += 1;
        // The entries of `parameters:` are read by `skill_expand::parse_params`: their keys are not the skill's.
        if indent(line) > 0 && last_key.as_deref() == Some("parameters") && !line.trim_start().starts_with("- ") {
            continue;
        }
        if let Some(item) = line.trim_start().strip_prefix("- ")
            && let Some(k) = &last_key
        {
            // A YAML list under the last key: kept as `a, b`.
            let entry = map.entry(k.clone()).or_insert_with(String::new);
            if !entry.is_empty() {
                entry.push_str(", ");
            }
            entry.push_str(item.trim().trim_matches(['"', '\'']));
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim();
            let v = match block_marker(v) {
                Some(folded) => block(&lines, &mut at, indent(line), folded),
                None => {
                    let mut v = v.to_string();
                    // A value that goes on, indented under its key (not a list, nor keys of its own).
                    while let Some(next) = lines.get(at).filter(|n| indent(n) > indent(line)) {
                        let next = next.trim();
                        let of_its_own = v.is_empty() && (next.ends_with(':') || next.contains(": "));
                        if next.is_empty() || next.starts_with('#') || next.starts_with("- ") || of_its_own {
                            break;
                        }
                        if !v.is_empty() {
                            v.push(' ');
                        }
                        v.push_str(next);
                        at += 1;
                    }
                    let v = v.trim_matches(['"', '\'']);
                    v.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(v).to_string()
                }
            };
            map.insert(k.trim().to_string(), v);
            last_key = Some(k.trim().to_string());
        }
    }
    (map, body.to_string())
}

/// `/NAME`: a prompt in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub prompt: String,
    pub path: PathBuf,
    pub source: String,
}

impl Command {
    /// The prompt with what was typed after the name: `$ARGUMENTS` is all of it, `$1`, `$2` its words; a prompt with
    /// neither gets it after.
    pub fn expand(&self, args: &str) -> String {
        expand(&self.prompt, args)
    }
}

pub fn expand(prompt: &str, args: &str) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut out = prompt.replace("$ARGUMENTS", args);
    let mut used = out != prompt;
    for i in (1..=9).rev() {
        let key = format!("${i}");
        if out.contains(&key) {
            used = true;
            out = out.replace(&key, words.get(i - 1).copied().unwrap_or(""));
        }
    }
    if !used && !args.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(args.trim());
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub source: String,
    /// Optional front matter. `when_to_use` joins the description in the model's note.
    pub when_to_use: String,
    pub argument_hint: String,
    /// The model may not load it (it is left out of the note and `skill` refuses it); `/name` still works.
    pub disable_model_invocation: bool,
    /// False: left out of the slash menu.
    pub user_invocable: bool,
    /// How it runs with `context: fork` ([`Skill::forks`]): what it may use, its model, the sub-agent it runs in.
    pub allowed_tools: Vec<String>,
    pub model: Option<String>,
    pub context: Option<String>,
    pub agent: Option<String>,
    /// Kept, not applied yet.
    pub paths: Vec<String>,
    pub parameters: Vec<crate::skill_expand::Param>,
}

impl Skill {
    /// It runs as a sub-agent's task, and only its report comes back (`context: fork`).
    pub fn forks(&self) -> bool {
        self.context.as_deref().is_some_and(|c| c.trim() == "fork")
    }
}

/// A front-matter flag: `true` (any case); anything else, or none, is `default`.
fn flag(fm: &BTreeMap<String, String>, key: &str, default: bool) -> bool {
    match fm.get(key).map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if v == "true" => true,
        Some(v) if v == "false" => false,
        _ => default,
    }
}

fn list_of(fm: &BTreeMap<String, String>, key: &str) -> Vec<String> {
    fm.get(key)
        .map(|v| v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubAgent {
    pub name: String,
    pub description: String,
    /// The tools it may use, of those its task gives it (empty: as given).
    pub tools: Vec<String>,
    pub model: Option<String>,
    /// It changes files in a git worktree of its own (`isolation: worktree`).
    pub own_worktree: bool,
    /// The program that does its tasks in place of a model of the session's (`app: NAME`): a name only, which the
    /// person's own settings give a program.
    pub app: Option<String>,
    /// The most minutes that program may work on one (`minutes: N`), where that is less than the person's setting.
    pub minutes: Option<u64>,
    pub instructions: String,
    pub path: PathBuf,
    pub source: String,
}

impl SubAgent {
    /// Its file is the person's own ([`sources`]' labels for their folders), not a project's, a plugin's or Arena's.
    pub fn is_the_persons(&self) -> bool {
        self.source == "yours" || self.source.starts_with("yours (")
    }
}

/// What `isolation` says for a git worktree of its own, in a sub-agent's front matter and in a `task` call.
pub const WORKTREE: &str = "worktree";

/// Everything found, by name, the best source first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Library {
    pub commands: Vec<Command>,
    pub skills: Vec<Skill>,
    pub agents: Vec<SubAgent>,
}

/// A description as one line of the model's note: a block's lines joined.
pub(crate) fn one_line(text: &str) -> String {
    text.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
}

pub(crate) fn md_files(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            md_files(&p, &format!("{prefix}{name}:"), out);
        } else if let Some(stem) = name.strip_suffix(".md") {
            out.push((format!("{prefix}{stem}"), p));
        }
    }
}

/// The file in a source's folder that names the skills turned off there, one name a line (`#` starts a comment).
/// In the project's `.code-arena` it turns a skill off for that project; in the person's folder, for every project.
pub const OFF_FILE: &str = "skills-off.txt";

/// The names of the skills turned off, as the project's and the person's [`OFF_FILE`] say (their union).
pub fn off_names(sources: &[Source]) -> std::collections::BTreeSet<String> {
    let mut off = std::collections::BTreeSet::new();
    // Only the person's own places say it: the project's and theirs, never a plugin's, an extension's or Arena's, which
    // are another's words and could switch off skills the person relies on.
    for src in sources.iter().filter(|s| s.label.starts_with("this project") || s.label.starts_with("yours")) {
        let Ok(text) = std::fs::read_to_string(src.dir.join(OFF_FILE)) else { continue };
        off.extend(
            text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()).map(String::from),
        );
    }
    off
}

/// Turns the skill `name` off or on in `dir`'s [`OFF_FILE`], keeping the file's other lines and comments as they
/// are. Returns whether the file changed.
pub fn set_off(dir: &Path, name: &str, off: bool) -> std::io::Result<bool> {
    if !good_skill_name(name) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("\"{name}\" is not a skill's name")));
    }
    let path = dir.join(OFF_FILE);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let names = |l: &str| l.split('#').next().unwrap_or("").trim() == name;
    let has = text.lines().any(names);
    if has == off {
        return Ok(false);
    }
    let mut out: Vec<String> = text.lines().filter(|l| off || !names(l)).map(String::from).collect();
    if off {
        out.push(name.to_string());
    }
    std::fs::create_dir_all(dir)?;
    let mut body = out.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    std::fs::write(&path, body)?;
    Ok(true)
}

static ONLY: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// For this run only: the skills named are the only ones (`-p --skills`); every other is left out of what [`load`]
/// reads, as if it were off. Set once, before the session reads its skills.
pub fn only_skills(names: Vec<String>) {
    let _ = ONLY.set(names);
}

/// Reads every source; a file of more than 200 KB is not read. A skill named in a source's [`OFF_FILE`] is left out
/// whole: the model's note, the `skill` tool and `/name` do not know it.
pub fn load(sources: &[Source]) -> Library {
    load_with(sources, true)
}

/// As [`load`], and the skills that are turned off are in the library too (for a view that lists them to turn them
/// on again). Nothing that talks to the model reads this one.
pub fn load_including_off(sources: &[Source]) -> Library {
    load_with(sources, false)
}

fn load_with(sources: &[Source], honour_off: bool) -> Library {
    let mut lib = Library::default();
    let off = if honour_off { off_names(sources) } else { Default::default() };
    let read = |p: &Path| {
        std::fs::metadata(p).ok().filter(|m| m.len() <= 200_000).and_then(|_| std::fs::read_to_string(p).ok())
    };
    for src in sources {
        let mut cmds = Vec::new();
        md_files(&src.dir.join("commands"), "", &mut cmds);
        for (name, path) in cmds {
            if lib.commands.iter().any(|c| c.name == name) {
                continue;
            }
            let Some(text) = read(&path) else { continue };
            let (fm, body) = front_matter(&text);
            lib.commands.push(Command {
                name,
                description: fm.get("description").cloned().unwrap_or_default(),
                argument_hint: fm.get("argument-hint").cloned().unwrap_or_default(),
                prompt: body.trim().to_string(),
                path,
                source: src.label.clone(),
            });
        }
        if let Ok(rd) = std::fs::read_dir(src.dir.join("skills")) {
            let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
            dirs.sort();
            for d in dirs {
                let path = d.join("SKILL.md");
                let Some(text) = read(&path) else { continue };
                let (fm, _) = front_matter(&text);
                let parameters = crate::skill_expand::parse_params(&text);
                let name = fm
                    .get("name")
                    .cloned()
                    .unwrap_or_else(|| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                if name.is_empty()
                    || off.contains(&name)
                    || ONLY.get().is_some_and(|only| !only.contains(&name))
                    || lib.skills.iter().any(|s| s.name == name)
                {
                    continue;
                }
                lib.skills.push(Skill {
                    name,
                    description: fm.get("description").cloned().unwrap_or_default(),
                    path,
                    source: src.label.clone(),
                    when_to_use: one_line(fm.get("when_to_use").map(String::as_str).unwrap_or_default()),
                    argument_hint: fm.get("argument-hint").cloned().unwrap_or_default(),
                    disable_model_invocation: flag(&fm, "disable-model-invocation", false),
                    user_invocable: flag(&fm, "user-invocable", true),
                    allowed_tools: list_of(&fm, "allowed-tools"),
                    model: fm.get("model").cloned().filter(|m| !m.is_empty() && m != "inherit"),
                    context: fm.get("context").cloned().filter(|m| !m.is_empty()),
                    agent: fm.get("agent").cloned().filter(|m| !m.is_empty()),
                    paths: list_of(&fm, "paths"),
                    parameters,
                });
            }
        }
        let mut agents = Vec::new();
        md_files(&src.dir.join("agents"), "", &mut agents);
        for (file_name, path) in agents {
            let Some(text) = read(&path) else { continue };
            let (fm, body) = front_matter(&text);
            let name = fm.get("name").cloned().unwrap_or(file_name);
            if lib.agents.iter().any(|a| a.name == name) {
                continue;
            }
            let tools = fm
                .get("tools")
                .map(|t| t.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
                .unwrap_or_default();
            lib.agents.push(SubAgent {
                name,
                description: fm.get("description").cloned().unwrap_or_default(),
                tools,
                model: fm.get("model").cloned().filter(|m| !m.is_empty() && m != "inherit"),
                app: fm.get("app").map(|a| a.trim().to_string()).filter(|a| !a.is_empty()),
                minutes: fm.get("minutes").and_then(|m| m.trim().parse().ok()).filter(|m| (1..=100_000).contains(m)),
                own_worktree: fm.get("isolation").is_some_and(|i| i.trim().eq_ignore_ascii_case(WORKTREE)),
                instructions: body.trim().to_string(),
                path,
                source: src.label.clone(),
            });
        }
    }
    // The built-in commands, read last: a command or a skill of the same name, the project's or yours, wins.
    for (name, description, hint, prompt) in BUILTIN_COMMANDS {
        if !lib.commands.iter().any(|c| c.name == *name) && !lib.skills.iter().any(|k| k.name == *name) {
            lib.commands.push(Command {
                name: (*name).into(),
                description: (*description).into(),
                argument_hint: (*hint).into(),
                prompt: (*prompt).into(),
                path: PathBuf::new(),
                source: BUILT_IN.into(),
            });
        }
    }
    lib
}

/// The commands that come with Code Arena: name, description, hint for what follows the name, prompt. Commands, not
/// skills, so they add nothing to the skills' note in every request.
const BUILTIN_COMMANDS: &[(&str, &str, &str, &str)] =
    &[("init", "Writes ARENA.md for this project, and starts its memory", "[what to stress]", INIT)];

/// `/init`: what the project's first session writes down, so the next ones do not find it out again.
const INIT: &str = "Write down how to work in this project, so later sessions do not find it out again.\n\n\
1. Read only what says how the project is built: manifests (Cargo.toml, package.json, pyproject.toml, go.mod, Makefile, \
and the like), scripts, CI files (.github/workflows and the like), and the README's headings. Do not read the source \
beyond a file or two to see its layout.\n\
2. Find the commands to build, test, lint and run it. Run each one once to check that it works; keep only those that did, \
and note a command that fails and why.\n\
3. Write ARENA.md in the repository root, at most 120 lines: the commands, the layout (where things live, one line each), \
the conventions the code follows and its linter does not enforce, and what not to do. Leave out what the code already says \
and what any programmer would know. If an ARENA.md is there already, do not overwrite it: show the edits you propose and \
make them only once they are agreed.\n\
4. Start the project's memory: .remember/MEMORY.md as a short index, with a topic file .remember/build.md for how it builds \
and tests (remember_project writes them; write_file where it is off). Never secrets.\n\
5. End with the files written and the commands you checked.\n\n\
Never invent a command or a path: write only what you found or ran.";

/// The most characters of the skills' note, where the setting says none (`skills.listChars` 0) and the window is wide.
pub const LIST_CHARS_MOST: usize = 8_000;
/// The fewest the note is cut to: the built-in names and a few lines of the person's.
pub const LIST_CHARS_LEAST: usize = 1_500;
/// A skill's line in the note: its description with `when_to_use`, at most this many characters.
const LINE_MOST: usize = 1_000;
/// Characters a token is taken as in the note's share of the window.
pub const CHARS_PER_TOKEN: f64 = 3.5;

/// The characters the skills' note may take: `setting` (`skills.listChars`) when it is above 0, else the lower of
/// 8,000 and 4% of the window (in tokens, at `chars_per_token`), and not below 1,500. A 16,384 window gives about
/// 2,300; 262,144 gives 8,000.
pub fn list_chars(setting: i64, window_tokens: u64, chars_per_token: f64) -> usize {
    if setting > 0 {
        return usize::try_from(setting).unwrap_or(LIST_CHARS_MOST).clamp(500, 200_000);
    }
    let share = (window_tokens as f64 * chars_per_token * 0.04) as usize;
    share.clamp(LIST_CHARS_LEAST, LIST_CHARS_MOST)
}

/// Which lines of the note go first when it is too long: Arena's, then the plugins' and extensions', then yours, then
/// the project's last.
fn drop_rank(source: &str) -> u8 {
    if source == "Arena's" {
        0
    } else if source.starts_with("the plugin") || source.starts_with("the extension") {
        1
    } else if source.starts_with("yours") {
        2
    } else {
        3
    }
}

fn cut_line(s: String, most: usize) -> String {
    if s.chars().count() <= most {
        return s;
    }
    let mut out: String = s.chars().take(most.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl Library {
    /// The note the model reads of the skills, with no cap (`validate` measures it so).
    pub fn skills_note(&self) -> Option<String> {
        self.skills_note_within(usize::MAX)
    }

    /// The note the model reads of the skills: a line for each of the project's and the person's, to load with `skill`
    /// when a task needs it; the built-in ones as one line of names (the `skill` tool loads any by name, and gives its
    /// description first), which keeps the note small in every request. A skill the model may not load
    /// (`disable-model-invocation`) is not in it. Within `max_chars` the lines go in the order of [`drop_rank`], the
    /// last of a rank first, and a line says how many are left out and how to find them (`skill` with `query`).
    pub fn skills_note_within(&self, max_chars: usize) -> Option<String> {
        let model_skills: Vec<&Skill> = self.skills.iter().filter(|k| !k.disable_model_invocation).collect();
        if model_skills.is_empty() {
            return None;
        }
        let head = "Skills: ways of doing tasks, written down. When a task matches one, load it with the skill tool first and follow it.\n";
        let mut lines: Vec<(u8, String)> = model_skills
            .iter()
            .filter(|k| k.source != BUILT_IN)
            .map(|k| {
                let mut text = one_line(&k.description);
                if !k.when_to_use.is_empty() {
                    text.push(' ');
                    text.push_str(&k.when_to_use);
                }
                (drop_rank(&k.source), format!("{}\n", cut_line(format!("- {}: {text}", k.name), LINE_MOST)))
            })
            .collect();
        let built: Vec<&str> = model_skills.iter().filter(|k| k.source == BUILT_IN).map(|k| k.name.as_str()).collect();
        let built_line = if built.is_empty() {
            String::new()
        } else {
            format!("Built-in skills, load with skill: {}\n", built.join(", "))
        };
        let size = |s: &str| s.chars().count();
        let mut total = size(head) + size(&built_line) + lines.iter().map(|l| size(&l.1)).sum::<usize>();
        let mut kept: Vec<bool> = vec![true; lines.len()];
        let mut left_out = 0usize;
        loop {
            let more_line = if left_out > 0 { format!("+{left_out} more: skill{{query}}\n").len() } else { 0 };
            if total + more_line <= max_chars {
                break;
            }
            let victim = (0..lines.len()).filter(|i| kept[*i]).min_by_key(|i| (lines[*i].0, std::cmp::Reverse(*i)));
            let Some(i) = victim else { break };
            kept[i] = false;
            left_out += 1;
            total -= size(&lines[i].1);
        }
        let mut s = String::from(head);
        for (i, (_, line)) in lines.drain(..).enumerate() {
            if kept[i] {
                s.push_str(&line);
            }
        }
        if left_out > 0 {
            s.push_str(&format!("+{left_out} more: skill{{query}}\n"));
        }
        s.push_str(&built_line);
        Some(s)
    }

    /// `/NAME words`: a command (it wins over a skill of the same name), or a skill used by the person.
    pub fn slash(&self, line: &str) -> Option<String> {
        self.slash_parts(line).map(|(text, _)| text)
    }

    /// As [`Library::slash`], and a skill used is put in `record` (and counted) at `now`.
    pub fn slash_recorded(&self, line: &str, record: &crate::skill_record::SkillRecord, now: i64) -> Option<String> {
        let (text, used) = self.slash_parts(line)?;
        match used {
            Some(Used::Inline(name, body)) => record.record(&name, &body, now),
            Some(Used::Forked(asked)) => record.ask(asked),
            None => {}
        }
        Some(text)
    }

    /// The words of `/NAME words` whose mentions are read: the command's or the skill's text, filled, and of a forked
    /// skill, whose text is its sub-agent's, what was typed after its name.
    pub fn slash_words(&self, line: &str) -> Option<String> {
        Some(match self.slash_parts(line)? {
            (_, Some(Used::Forked(asked))) => asked.args,
            (text, _) => text,
        })
    }

    /// A message made of `/NAME` earlier (`text`) begins a turn once more: the forked skills it asks for are asked
    /// for again, so that the turn runs them as it did.
    pub fn ask_again(&self, text: &str, record: &crate::skill_record::SkillRecord) {
        for k in self.skills.iter().filter(|k| k.forks()) {
            let says = forked_says(&k.name);
            for rest in text.split(&says).skip(1) {
                let call = serde_json::Deserializer::from_str(rest).into_iter::<Value>().next();
                let Some(Ok(call)) = call else { continue };
                let line = format!("/{} {}", k.name, call["args"].as_str().unwrap_or_default());
                if let Some((said, Some(Used::Forked(asked)))) = self.slash_parts(&line)
                    && text.contains(&said)
                {
                    record.ask(asked);
                }
            }
        }
    }

    /// The text, and for a skill what is kept of its use.
    fn slash_parts(&self, line: &str) -> Option<(String, Option<Used>)> {
        let rest = line.strip_prefix('/')?;
        let (name, args) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if let Some(c) = self.commands.iter().find(|c| c.name == name) {
            return Some((c.expand(args), None));
        }
        let k = self.skills.iter().find(|k| k.name == name)?;
        let text = std::fs::read_to_string(&k.path).ok()?;
        let (_, body) = front_matter(&text);
        let dir = k.path.parent().unwrap_or(Path::new("."));
        let filled = crate::skill_expand::expand_skill(body.trim(), &k.parameters, args, dir);
        let mut out = format!(
            "Use the skill {name}: follow its instructions below for this request.\n\n<skill name=\"{name}\">\n{filled}\n</skill>"
        );
        if !args.is_empty() && !crate::skill_expand::asks_for_arguments(&body, &k.parameters) {
            out.push_str(&format!("\n\nThe request: {args}"));
        }
        if k.forks() {
            // The turn makes this call itself, first ([`crate::Agent::turn`]); where the message joins a turn that
            // runs, the model makes it.
            let call = json!({"name": name, "args": args});
            let said = format!("{}{call}, once, and go by its report.", forked_says(name));
            let asked = crate::skill_record::Asked {
                name: name.to_string(),
                args: args.to_string(),
                said: said.clone(),
                inline: out,
                body: filled,
                with: Default::default(),
            };
            return Some((said, Some(Used::Forked(asked))));
        }
        Some((out, Some(Used::Inline(name.to_string(), filled))))
    }
}

/// How the message of a forked skill begins, before the call.
fn forked_says(name: &str) -> String {
    format!("Use the skill {name}: it runs as a sub-agent's task. Call skill with ")
}

/// A skill the person used by `/NAME`: its name and filled instructions, or one that runs in a sub-agent.
enum Used {
    Inline(String, String),
    Forked(crate::skill_record::Asked),
}

/// The `skill` tool: a skill's instructions, and the files beside it, one at a time.
pub struct SkillTool {
    pub sources: Vec<Source>,
    /// The skills loaded in the session (shared with it), and counted.
    pub record: crate::skill_record::SkillRecord,
    /// Unix seconds now; a test gives its own.
    pub clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Who runs a skill with `context: fork`; none: every skill is followed inline.
    pub tasks: Option<Arc<crate::task::TaskTool>>,
}

/// Unix seconds by the system's clock.
pub fn system_clock() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl SkillTool {
    pub fn new(sources: Vec<Source>) -> Self {
        Self { sources, record: Default::default(), clock: Arc::new(system_clock), tasks: None }
    }
}

#[async_trait::async_trait]
impl Tool for SkillTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "skill".into(),
            description: "Loads a skill's instructions by its name (the skills are listed in the system prompt), with `args` for what it is to do; `file`: one beside its SKILL.md. Not sure which fits: skill{query}.".into(),
            parameters: json!({"type": "object", "properties": {"name": {"type": "string"}, "args": {"type": "string"}, "query": {"type": "string"}, "file": {"type": "string", "description": "A file beside SKILL.md, by its path in the skill's folder."}}, "required": []}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        let s = |k: &str| args.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
        s("name").or(s("query")).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let text = |k: &str| args.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
        let lib = load(&self.sources);
        let loadable: Vec<&Skill> = lib.skills.iter().filter(|k| !k.disable_model_invocation).collect();
        let Some(name) = text("name") else {
            let Some(query) = text("query") else {
                return Output::error("Give the skill's name, or a query to find one by.");
            };
            let hits = crate::skill_record::rank(&loadable, query, 5);
            if hits.is_empty() {
                return Output::ok(format!("No skill matches \"{query}\"."));
            }
            let lines: Vec<String> = hits.iter().map(|k| format!("{}: {}", k.name, one_line(&k.description))).collect();
            return Output::ok(lines.join("\n"));
        };
        let args_text = text("args").unwrap_or_default();
        // One the person typed `/NAME` for may be loaded, this once, though the model may not choose it.
        let asked = ctx.owner.is_session().then(|| self.record.take_asked(name)).flatten();
        let Some(k) = lib.skills.iter().find(|k| k.name == name && (asked.is_some() || !k.disable_model_invocation))
        else {
            if lib.skills.iter().any(|k| k.name == name) {
                return Output::error(format!(
                    "The skill {name} is for the person to start (/{name}): the model does not load it."
                ));
            }
            let names: Vec<&str> = loadable.iter().map(|k| k.name.as_str()).collect();
            // Asked for as a skill, and a tool of ours where there is a screen.
            let tool = crate::mend::meant(name).filter(|t| *t == ca_tools::screen::NAME);
            let tool = tool.map(|t| format!(" {t} is a tool, where you have it: call that.")).unwrap_or_default();
            return Output::error(format!("No skill named {name}.{tool} The skills: {}.", names.join(", ")));
        };
        let dir = k.path.parent().unwrap_or(Path::new("."));
        if let Some(file) = args.get("file").and_then(Value::as_str) {
            if file.split(['/', '\\']).any(|p| p == "..") || Path::new(file).is_absolute() {
                return Output::error("A skill's file is named by its path in the skill's folder.");
            }
            return match std::fs::read_to_string(dir.join(file)) {
                Ok(t) => Output::ok(t),
                Err(e) => Output::error(format!("{file}: {e}")),
            };
        }
        let Ok(text) = std::fs::read_to_string(&k.path) else {
            return Output::error(format!("{} could not be read", k.path.display()));
        };
        let (_, body) = front_matter(&text);
        let filled = crate::skill_expand::expand_skill(body.trim(), &k.parameters, args_text, dir);
        // Forked from the session's own agent; a sub-agent has none of its own, and follows it inline.
        if k.forks()
            && ctx.owner.is_session()
            && let Some(tasks) = &self.tasks
        {
            let mut prompt = filled.clone();
            if !args_text.is_empty() && !crate::skill_expand::asks_for_arguments(&body, &k.parameters) {
                prompt.push_str(&format!("\n\nThe request: {args_text}"));
            }
            prompt.push_str(&beside(dir));
            let fork = crate::task::Fork {
                skill: &k.name,
                agent: k.agent.as_deref(),
                model: k.model.as_deref(),
                allowed: &k.allowed_tools,
                with: asked.unwrap_or_default(),
            };
            if let Some(o) = tasks.fork(fork, prompt, ctx).await {
                self.record.count(&k.name, (self.clock)());
                return o;
            }
        }
        // What the session's record keeps goes back to its own context after a compaction: not what a sub-agent read
        // of a skill meant to stay out of it.
        if k.forks() && !ctx.owner.is_session() {
            self.record.count(&k.name, (self.clock)());
        } else {
            self.record.record(&k.name, &filled, (self.clock)());
        }
        // A built-in skill is listed by its name alone: its description comes with its instructions.
        let mut out = String::new();
        if k.source == BUILT_IN
            && let Some(first) = k.description.lines().next().filter(|l| !l.is_empty())
        {
            out.push_str(first);
            out.push_str("\n\n");
        }
        out.push_str(&filled);
        out.push_str(&beside(dir));
        Output::ok(out)
    }
}

/// What a skill's instructions end with where it has files beside it: its folder and their names.
fn beside(dir: &Path) -> String {
    let (files, more) = crate::skill_record::files_beside(dir, 10);
    if files.is_empty() {
        return String::new();
    }
    let base = dir.to_string_lossy().replace('\\', "/");
    let extra = if more > 0 { format!(" and {more} more") } else { String::new() };
    format!("\n\nBase directory: {base}\n(Files beside it, to read with skill and file: {}{extra}.)", files.join(", "))
}

pub fn skill_tool(sources: Vec<Source>) -> Arc<dyn Tool> {
    Arc::new(SkillTool::new(sources))
}

/// The tool with the session's record of skills loaded (shared with its commands and its turns), and the crew that
/// runs a skill with `context: fork`.
pub fn skill_tool_recording(
    sources: Vec<Source>,
    record: crate::skill_record::SkillRecord,
    tasks: Arc<crate::task::TaskTool>,
) -> Arc<dyn Tool> {
    Arc::new(SkillTool { record, tasks: Some(tasks), ..SkillTool::new(sources) })
}

#[cfg(test)]
mod skills_v2_tests;

#[cfg(test)]
mod builtin_tests {
    use super::*;

    #[test]
    fn the_list_names_every_skill_folder() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills");
        let mut folders: Vec<String> = std::fs::read_dir(&dir)
            .expect("skills")
            .flatten()
            .filter(|e| e.path().join("SKILL.md").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        folders.sort();
        let listed: Vec<String> = crate::builtin_skills::ALL.iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(listed, folders, "run python3 scripts/builtin-skills.py");
    }

    #[test]
    fn init_is_a_built_in_command_that_a_commands_of_the_same_name_replaces() {
        let d = tempfile::tempdir().expect("temp");
        let (repo, config, data) = (d.path().join("repo"), d.path().join("config"), d.path().join("data"));
        keep_builtin(&data, &[], true).expect("kept");
        let srcs = sources(&repo, &config, None, Some(&data), &Default::default());
        let lib = load(&srcs);
        let init = lib.commands.iter().find(|c| c.name == "init").expect("init");
        assert_eq!(init.source, "built in");
        let said = lib.slash("/init stress the tests").expect("expands");
        assert_eq!(said, format!("{INIT}\n\nstress the tests"));
        for part in [
            "manifests",
            "Run each one once",
            "at most 120 lines",
            ".remember/MEMORY.md",
            ".remember/build.md",
            "do not overwrite",
        ] {
            assert!(said.contains(part), "{part}");
        }
        assert!(!lib.skills_note().expect("note").contains("init"), "{}", lib.skills_note().expect("note"));
        // Nothing is added to what every request carries.
        assert!(!lib.skills.iter().any(|k| k.name == "init"));
        // The project's own command of the name wins.
        write_command(&repo.join(".code-arena/commands/init.md"), "Ours.");
        let lib = load(&srcs);
        assert_eq!(lib.slash("/init").as_deref(), Some("Ours."));
        assert_eq!(lib.commands.iter().filter(|c| c.name == "init").count(), 1);
    }

    fn write_command(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    #[test]
    fn the_skills_note_names_the_built_in_skills_and_describes_the_others() {
        let d = tempfile::tempdir().expect("temp");
        let (repo, config, data) = (d.path().join("repo"), d.path().join("config"), d.path().join("data"));
        keep_builtin(&data, &[], true).expect("kept");
        let lib = load(&sources(&repo, &config, None, Some(&data), &Default::default()));
        let note = lib.skills_note().expect("note");
        assert_eq!(lib.skills.len(), crate::builtin_skills::ALL.len());
        assert!(note.len() < 900, "{} B: {note}", note.len());
        for (name, _) in crate::builtin_skills::ALL {
            assert!(note.contains(name), "{name}");
        }
        assert!(note.contains("\nBuilt-in skills, load with skill: "), "{note}");
        assert!(!note.contains("\n- "), "no description line of a built-in: {note}");
        // A project's skill keeps its description, before the built-in names.
        std::fs::create_dir_all(repo.join(".code-arena/skills/ship")).expect("mkdir");
        std::fs::write(
            repo.join(".code-arena/skills/ship/SKILL.md"),
            "---\nname: ship\ndescription: How we ship\nmore\n---\nTag it.",
        )
        .expect("w");
        let lib = load(&sources(&repo, &config, None, Some(&data), &Default::default()));
        let with = lib.skills_note().expect("note");
        assert!(with.contains("\n- ship: How we ship\nBuilt-in skills, load with skill: "), "{with}");
        // No skills at all: no note.
        assert!(Library::default().skills_note().is_none());
    }

    #[tokio::test]
    async fn the_skill_tool_gives_a_built_in_skills_description_before_its_body() {
        let d = tempfile::tempdir().expect("temp");
        let (repo, config, data) = (d.path().join("repo"), d.path().join("config"), d.path().join("data"));
        std::fs::create_dir_all(&repo).expect("mkdir");
        keep_builtin(&data, &[], true).expect("kept");
        let srcs = sources(&repo, &config, None, Some(&data), &Default::default());
        let lib = load(&srcs);
        let k = lib.skills.iter().find(|k| k.name == "debug").expect("debug");
        let first = k.description.lines().next().expect("description").to_string();
        let ws = ca_workspace::Workspace::open(&repo, &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        let o = SkillTool::new(srcs).run(json!({"name": "debug"}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        let text = std::fs::read_to_string(&k.path).expect("read");
        let (_, body) = front_matter(&text);
        // Its `{{problem}}` is filled (the default, with no arguments), not left in the text.
        let dir = k.path.parent().expect("dir");
        let filled = crate::skill_expand::expand_skill(body.trim(), &k.parameters, "", dir);
        assert!(!filled.contains("{{"), "{filled}");
        assert_eq!(o.text, format!("{first}\n\n{filled}"));
    }

    #[test]
    fn built_in_skills_are_read_last_and_those_turned_off_left_out() {
        let d = tempfile::tempdir().expect("temp");
        let (repo, config, data) = (d.path().join("repo"), d.path().join("config"), d.path().join("data"));
        keep_builtin(&data, &["translate".to_string()], true).expect("kept");
        std::fs::create_dir_all(repo.join(".code-arena/skills/code-review")).expect("mkdir");
        std::fs::write(
            repo.join(".code-arena/skills/code-review/SKILL.md"),
            "---\nname: code-review\ndescription: ours\n---\nOur way.",
        )
        .expect("w");
        keep_arena(
            &data,
            &[
                (
                    "from-arena".into(),
                    BTreeMap::from([("SKILL.md".into(), "---\nname: from-arena\ndescription: Arena's\n---\nx".into())]),
                ),
                ("sneaky".into(), BTreeMap::from([("../../escape.md".into(), "no".into())])),
                ("Bad Name".into(), BTreeMap::new()),
            ],
        )
        .expect("arena");
        let lib = load(&sources(&repo, &config, None, Some(&data), &Default::default()));
        let review = lib.skills.iter().find(|k| k.name == "code-review").expect("review");
        assert_eq!(review.description, "ours");
        assert!(lib.skills.iter().any(|k| k.name == "debug" && k.source == "built in"));
        assert!(lib.skills.iter().any(|k| k.name == "from-arena" && k.source == "Arena's"));
        assert!(!lib.skills.iter().any(|k| k.name == "translate"));
        assert!(!data.join("escape.md").exists() && !d.path().join("escape.md").exists());
        // Built-in skills off: none.
        keep_builtin(&data, &[], false).expect("none");
        assert!(
            !load(&sources(&repo, &config, None, Some(&data), &Default::default()))
                .skills
                .iter()
                .any(|k| k.source == "built in")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    #[test]
    fn front_matter_reads_blocks_and_values_that_go_on() {
        let (fm, body) = front_matter(
            "---\nname: a\ndescription: >-\n  Use when\n  shipping.\nhint: |\n  one\n  two\nlong: starts here\n  and ends there\nunder:\n  only this line\nmetadata:\n  author: me\ntools:\n  - read_file\n  - grep\n---\nBody.\n",
        );
        let of = |k: &str| fm.get(k).map(String::as_str);
        assert_eq!(of("description"), Some("Use when shipping."));
        assert_eq!(of("hint"), Some("one\ntwo"));
        assert_eq!(of("long"), Some("starts here and ends there"));
        assert_eq!(of("under"), Some("only this line"));
        assert_eq!((of("metadata"), of("author")), (Some(""), Some("me")));
        assert_eq!(of("tools"), Some("read_file, grep"));
        assert_eq!(body, "Body.\n");
    }

    #[test]
    fn front_matter_with_lists() {
        let (fm, body) = front_matter(
            "---\nname: reviewer\ndescription: \"Reviews\"\ntools: [read_file, grep]\nmodel: inherit\nlist:\n  - a\n  - b\n---\nYou review.\n",
        );
        assert_eq!(fm["name"], "reviewer");
        assert_eq!(fm["description"], "Reviews");
        assert_eq!(fm["tools"], "read_file, grep");
        assert_eq!(fm["list"], "a, b");
        assert_eq!(body, "You review.\n");
        let (none, all) = front_matter("no front matter");
        assert!(none.is_empty());
        assert_eq!(all, "no front matter");
    }

    #[test]
    fn arguments_go_where_the_prompt_says() {
        assert_eq!(expand("Fix $ARGUMENTS now", "the parser"), "Fix the parser now");
        assert_eq!(expand("Compare $1 with $2", "a b"), "Compare a with b");
        assert_eq!(expand("Review this branch.", "carefully"), "Review this branch.\n\ncarefully");
        assert_eq!(expand("Review.", ""), "Review.");
    }

    #[test]
    fn the_projects_win_over_the_persons_and_folders_make_names() {
        let d = tempfile::tempdir().expect("temp");
        let repo = d.path().join("repo");
        let cfg = d.path().join("cfg");
        write(&repo.join(".code-arena/commands/review.md"), "---\ndescription: the project's\n---\nReview it.");
        write(&repo.join(".other/commands/git/commit.md"), "Commit $ARGUMENTS");
        write(&cfg.join("commands/review.md"), "mine");
        write(
            &repo.join(".other/skills/release/SKILL.md"),
            "---\nname: release\ndescription: How to release\n---\nStep 1: tag.",
        );
        write(&repo.join(".other/skills/release/checklist.md"), "- tests");
        write(
            &cfg.join("agents/reviewer.md"),
            "---\nname: reviewer\ntools: read_file, grep\nmodel: qwen-small\n---\nYou review.",
        );
        let lib = load(&sources(&repo, &cfg, None, None, &ca_core::compat::Agents::new(&["other".into()])));
        let names: Vec<&str> = lib.commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["review", "git:commit", "init"]);
        assert_eq!(lib.commands[0].description, "the project's");
        assert_eq!(lib.slash("/git:commit the fix").as_deref(), Some("Commit the fix"));
        assert!(lib.slash("/release 2.0").expect("skill").contains("Step 1: tag."));
        assert_eq!(lib.agents[0].tools, vec!["read_file", "grep"]);
        assert_eq!(lib.agents[0].model.as_deref(), Some("qwen-small"));
        assert!(lib.skills_note().expect("note").contains("- release: How to release"));
        assert!(lib.slash("/nothing").is_none());
    }

    #[tokio::test]
    async fn the_skill_tool_reads_a_skill_and_its_files() {
        let d = tempfile::tempdir().expect("temp");
        write(&d.path().join(".code-arena/skills/release/SKILL.md"), "---\nname: release\n---\nTag it.");
        write(&d.path().join(".code-arena/skills/release/notes.md"), "Notes.");
        let t = SkillTool::new(sources(d.path(), &d.path().join("cfg"), None, None, &Default::default()));
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        let o = t.run(json!({"name": "release"}), &ctx).await;
        let base = d.path().join(".code-arena/skills/release").to_string_lossy().replace('\\', "/");
        assert_eq!(
            o.text,
            format!("Tag it.\n\nBase directory: {base}\n(Files beside it, to read with skill and file: notes.md.)")
        );
        assert_eq!(t.run(json!({"name": "release", "file": "notes.md"}), &ctx).await.text, "Notes.");
        assert!(t.run(json!({"name": "release", "file": "../../x"}), &ctx).await.is_error);
    }
}
