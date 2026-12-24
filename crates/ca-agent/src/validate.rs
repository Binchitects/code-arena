//! Checks a project's agent set-up the way the loader reads it, and says what the loader would drop without a word.
//!
//! What `library::load` cannot use it leaves out silently: a skill with no `description:` is listed with an empty line
//! the model cannot choose by, a second skill of a name already taken is skipped, a sub-agent that names a tool there
//! is not, a file past 200 kB is not read. Each is found only when a task goes wrong and nobody can say why. This
//! reads the same folders and says each one, with the file, and measures what is always in the request (the skills'
//! note, the sub-agents' note, the instruction files): text that costs the window, and the first seconds, on every
//! step of every turn. The idea and its size caps are harness2's (Google Research, "Recursive Agent Harnessing for an
//! Open World"): a harness is changed only if it stays valid and its always-on text stays small.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::instructions::Instruction;
use crate::library::{Library, Source, front_matter, md_files};

/// The most characters of always-on text before it is said to be too much: the skills' lines, the sub-agents' lines,
/// one instruction file, and all of them together.
pub const ALWAYS_ON_LIMIT: usize = 6_000;

/// The most a skill's `description:` takes before it is said to be too long: it is the only part of the skill the
/// model reads in every request.
pub const DESCRIPTION_LIMIT: usize = 400;

/// What the loader reads at most of one file.
const FILE_LIMIT: u64 = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// The loader drops it or it cannot work.
    Error,
    /// It works, and costs more than it should or is likely a mistake.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub path: PathBuf,
    pub what: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// Characters the library puts in every request, by part.
    pub always_on: BTreeMap<&'static str, usize>,
    pub skills: usize,
    pub agents: usize,
    pub commands: usize,
    /// The rules found (`crate::rules`), each with when it is read.
    pub rules: Vec<String>,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.findings.iter().filter(|f| f.level == Level::Error).count()
    }

    pub fn warnings(&self) -> usize {
        self.findings.iter().filter(|f| f.level == Level::Warning).count()
    }

    pub fn always_on_total(&self) -> usize {
        self.always_on.values().sum()
    }

    /// The report as lines for a person.
    pub fn text(&self) -> String {
        let mut out = format!(
            "{} skills, {} sub-agents, {} commands; always in the request: {} characters ({})\n",
            self.skills,
            self.agents,
            self.commands,
            self.always_on_total(),
            self.always_on.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
        );
        if !self.rules.is_empty() {
            out.push_str(&format!("rules: {}\n", self.rules.join(", ")));
        }
        let mut found: Vec<&Finding> = self.findings.iter().collect();
        found.sort_by(|a, b| (a.level, &a.path).cmp(&(b.level, &b.path)));
        for f in found {
            let tag = if f.level == Level::Error { "error  " } else { "warning" };
            out.push_str(&format!("{tag} {}: {}\n", f.path.display(), f.what));
        }
        if self.findings.is_empty() {
            out.push_str("Nothing wrong found.\n");
        }
        out
    }
}

/// Every file the loader reads under `sources`, checked, with the always-on size of what it makes and of the
/// instruction files as the session reads them (`instructions::read_all`).
///
/// `tools` are the names of the tools a sub-agent may be given; an empty slice leaves that check out.
pub fn check(sources: &[Source], tools: &[String], instructions: &[Instruction]) -> Report {
    check_with(sources, tools, &[], instructions)
}

/// [`check`], with the names of the programs the person's own settings give for `app:` (`apps.acp`).
pub fn check_with(sources: &[Source], tools: &[String], programs: &[String], instructions: &[Instruction]) -> Report {
    let mut r = Report::default();
    let lib: Library = crate::library::load(sources);
    r.skills = lib.skills.len();
    r.agents = lib.agents.len();
    r.commands = lib.commands.iter().filter(|c| !c.path.as_os_str().is_empty()).count();

    // The skills' note, as the model reads it: a line for each of the project's and the person's.
    let skills_note = lib.skills_note().unwrap_or_default();
    r.always_on.insert("skills", skills_note.chars().count());
    let agents_note: usize =
        lib.agents.iter().map(|a| a.name.len() + crate::library::one_line(&a.description).len() + 6).sum();
    r.always_on.insert("sub-agents", agents_note);

    for src in sources {
        skills_of(src, &mut r);
        agents_of(src, &mut r, tools, programs);
        commands_of(src, &mut r);
    }
    let mut said = false;
    for (part, n) in r.always_on.clone() {
        if n > ALWAYS_ON_LIMIT {
            said = true;
            r.findings.push(Finding {
                level: Level::Warning,
                path: PathBuf::from(part),
                what: format!(
                    "{n} characters in every request (more than {ALWAYS_ON_LIMIT}): cut a line, or make it a skill the model loads when it needs it"
                ),
            });
        }
    }
    for i in instructions {
        let n = i.text.chars().count();
        *r.always_on.entry("instructions").or_insert(0) += n;
        if n > ALWAYS_ON_LIMIT {
            said = true;
            r.findings.push(Finding {
                level: Level::Warning,
                path: i.path.clone(),
                what: format!("{n} characters, all of them in every request (more than {ALWAYS_ON_LIMIT}): keep what holds for every task, and make the rest a skill"),
            });
        }
    }
    let total = r.always_on_total();
    if !said && total > ALWAYS_ON_LIMIT {
        r.findings.push(Finding {
            level: Level::Warning,
            path: PathBuf::from("all together"),
            what: format!(
                "{total} characters in every request (more than {ALWAYS_ON_LIMIT}): keep what holds for every task, and make the rest a skill"
            ),
        });
    }
    r
}

fn read(path: &Path, r: &mut Report) -> Option<String> {
    let len = std::fs::metadata(path).ok()?.len();
    if len > FILE_LIMIT {
        r.findings.push(Finding {
            level: Level::Error,
            path: path.into(),
            what: format!("{len} bytes: the loader reads no file past {FILE_LIMIT}, so this one is left out"),
        });
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// One folder's skills. A name the folder of another source has too is the documented order (the project's over
/// yours, yours over Arena's and the built-in ones), and is not said.
fn skills_of(src: &Source, r: &mut Report) {
    let mut names: BTreeMap<String, PathBuf> = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(src.dir.join("skills")) else { return };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        let file = d.join("SKILL.md");
        if !file.is_file() {
            if d.is_dir() {
                r.findings.push(Finding {
                    level: Level::Warning,
                    path: d,
                    what: "a skill folder with no SKILL.md: it is not loaded".into(),
                });
            }
            continue;
        }
        let Some(text) = read(&file, r) else { continue };
        let (fm, body) = front_matter(&text);
        let folder = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = fm.get("name").cloned().unwrap_or_else(|| folder.clone());
        match fm.get("description").map(|s| s.trim()) {
            None | Some("") => r.findings.push(Finding {
                level: Level::Error,
                path: file.clone(),
                what: "no `description:` in its front matter: the model sees a bare name and cannot tell when to load it".into(),
            }),
            Some(desc) if desc.chars().count() > DESCRIPTION_LIMIT => r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: format!(
                    "its description is {} characters (past {DESCRIPTION_LIMIT}): it is in every request, so keep the when-to-use and put the how in the body",
                    desc.chars().count()
                ),
            }),
            _ => {}
        }
        if let Some(n) = fm.get("name").filter(|n| **n != folder) {
            r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: format!(
                    "named \"{n}\" in its front matter but kept in the folder \"{folder}\": it is loaded as \"{n}\""
                ),
            });
        }
        if !crate::library::good_skill_name(&name) {
            r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: format!(
                    "\"{name}\" loads here, but a skill that is shared is named in lowercase letters, digits, dashes and underscores"
                ),
            });
        }
        if body.trim().is_empty() {
            r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: "no instructions after the front matter".into(),
            });
        }
        for what in skill_key_findings(&text, &fm) {
            r.findings.push(Finding { level: Level::Warning, path: file.clone(), what });
        }
        match names.get(&name) {
            Some(first) => r.findings.push(Finding {
                level: Level::Error,
                path: file,
                what: format!("a skill named \"{name}\" is already taken by {}: this one is skipped", first.display()),
            }),
            None => {
                names.insert(name, file);
            }
        }
    }
}

/// The keys a skill's front matter may have. `title`, `learned`, `updated`, `sessions` and `metadata` are written by
/// Code Arena itself or by other tools and are kept as they are.
pub const SKILL_KEYS: &[&str] = &[
    "name",
    "description",
    "when_to_use",
    "argument-hint",
    "disable-model-invocation",
    "user-invocable",
    "allowed-tools",
    "model",
    "context",
    "agent",
    "paths",
    "parameters",
    "title",
    "learned",
    "updated",
    "sessions",
    "metadata",
];

/// Of those, the keys that are read and kept but do nothing yet.
pub const SKILL_KEYS_WITHOUT_EFFECT: &[&str] = &["paths"];

/// The keys that say how a skill's sub-agent runs: they do nothing without `context: fork`.
const FORK_KEYS: &[&str] = &["allowed-tools", "model", "agent"];

/// What is wrong or idle in a skill's front matter keys and values.
pub fn skill_key_findings(text: &str, fm: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for k in crate::skill_expand::top_level_keys(text) {
        if seen.contains(&k) {
            continue;
        }
        if !SKILL_KEYS.contains(&k.as_str()) {
            out.push(format!("`{k}:` is not a key a skill has: it is ignored"));
        } else if SKILL_KEYS_WITHOUT_EFFECT.contains(&k.as_str()) {
            out.push(format!("`{k}:` is read and kept, but has no effect yet"));
        } else if FORK_KEYS.contains(&k.as_str()) && fm.get("context").is_none_or(|c| c.trim() != "fork") {
            out.push(format!("`{k}:` has an effect only with `context: fork`"));
        }
        seen.push(k);
    }
    for k in ["disable-model-invocation", "user-invocable"] {
        if let Some(v) = fm.get(k).map(|v| v.trim().to_ascii_lowercase())
            && v != "true"
            && v != "false"
        {
            out.push(format!("`{k}:` is {v:?}: it is true or false (it counts as not set)"));
        }
    }
    if let Some(c) = fm.get("context").map(|c| c.trim())
        && !c.is_empty()
        && c != "inline"
        && c != "fork"
    {
        out.push(format!("`context:` is {c:?}: it is inline or fork"));
    }
    let params = crate::skill_expand::parse_params(text);
    let mut names: Vec<&str> = Vec::new();
    for p in &params {
        if names.contains(&p.name.as_str()) {
            out.push(format!("the parameter \"{}\" is declared twice", p.name));
        }
        names.push(&p.name);
    }
    if fm.contains_key("parameters") && params.is_empty() {
        out.push("`parameters:` declares none that has a name of letters, digits, `_` or `-`".into());
    }
    out
}

fn agents_of(src: &Source, r: &mut Report, tools: &[String], programs: &[String]) {
    let mut files = Vec::new();
    md_files(&src.dir.join("agents"), "", &mut files);
    let mut names: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (file_name, file) in files {
        let Some(text) = read(&file, r) else { continue };
        let (fm, body) = front_matter(&text);
        let name = fm.get("name").cloned().unwrap_or(file_name);
        match names.get(&name) {
            Some(first) => r.findings.push(Finding {
                level: Level::Error,
                path: file.clone(),
                what: format!(
                    "a sub-agent named \"{name}\" is already taken by {}: this one is skipped",
                    first.display()
                ),
            }),
            None => {
                names.insert(name, file.clone());
            }
        }
        if fm.get("description").map(|s| s.trim().is_empty()).unwrap_or(true) {
            r.findings.push(Finding {
                level: Level::Error,
                path: file.clone(),
                what: "no `description:`: the main agent chooses a sub-agent by it, so this one is never chosen".into(),
            });
        }
        if body.trim().is_empty() {
            r.findings.push(Finding {
                level: Level::Error,
                path: file.clone(),
                what: "no instructions after the front matter".into(),
            });
        }
        if let Some(i) = fm.get("isolation").filter(|i| !i.trim().eq_ignore_ascii_case(crate::library::WORKTREE)) {
            r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: format!(
                    "`isolation: {i}` does nothing: the one there is, is `worktree` (a git worktree of its own)"
                ),
            });
        }
        if let Some(app) = fm.get("app").map(|a| a.trim()).filter(|a| !a.is_empty()) {
            let mut warn = |what: String| r.findings.push(Finding { level: Level::Warning, path: file.clone(), what });
            if crate::apps::AppKind::parse(app).is_none() && !programs.iter().any(|p| p == app) {
                warn(format!(
                    "`app: {app}` names a program your own settings do not: its tasks are refused until they name it, under \"apps.acp\" (a command or a path here is never started)"
                ));
            }
            if fm.contains_key("tools") {
                warn("`tools:` does not hold the program `app:` names: it has tools of its own".into());
            }
            if fm.get("minutes").is_some_and(|m| m.trim().parse::<u64>().map_or(true, |m| m == 0)) {
                warn("`minutes:` takes a whole number from 1: it does nothing as it is".into());
            }
        }
        let Some(listed) = fm.get("tools").filter(|_| !tools.is_empty()) else { continue };
        let listed: Vec<&str> = listed.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
        // An MCP server's tool is not known without asking the server.
        let known = |t: &str| t.starts_with("mcp__") || tools.iter().any(|k| k == t);
        let none = !listed.is_empty() && !listed.iter().any(|t| known(t));
        if none {
            r.findings.push(Finding {
                level: Level::Error,
                path: file.clone(),
                what: format!(
                    "none of its tools ({}) is one a sub-agent is given: unless an MCP server has tools of these very names, it runs with no tools",
                    listed.join(", ")
                ),
            });
            continue;
        }
        for t in listed.into_iter().filter(|t| !known(t)) {
            r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: format!("lists the tool \"{t}\", which is not one a sub-agent is given (names are matched exactly): it is left out unless an MCP server has it"),
            });
        }
    }
}

fn commands_of(src: &Source, r: &mut Report) {
    let mut files = Vec::new();
    md_files(&src.dir.join("commands"), "", &mut files);
    for (_, file) in files {
        let Some(text) = read(&file, r) else { continue };
        let (_, body) = front_matter(&text);
        if body.trim().is_empty() {
            r.findings.push(Finding {
                level: Level::Error,
                path: file,
                what: "a command with no prompt after the front matter".into(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn src(dir: &Path) -> Vec<Source> {
        vec![Source { label: "the project's".into(), dir: dir.to_path_buf() }]
    }

    fn what(r: &Report) -> Vec<String> {
        r.findings.iter().map(|f| format!("{:?}: {}", f.level, f.what)).collect()
    }

    #[test]
    fn a_sound_set_up_has_nothing_wrong() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "skills/ship/SKILL.md", "---\nname: ship\ndescription: When to ship a release\n---\nSteps.\n");
        write(
            d.path(),
            "agents/review.md",
            "---\nname: review\ndescription: Reviews a change\ntools: read_file, grep\n---\nLook.\n",
        );
        write(d.path(), "commands/fix.md", "---\ndescription: Fix it\n---\nFix $ARGUMENTS\n");
        let r = check(&src(d.path()), &["read_file".into(), "grep".into()], &[]);
        assert_eq!(what(&r), Vec::<String>::new());
        assert_eq!((r.skills, r.agents, r.commands), (1, 1, 1));
        assert!(r.text().contains("Nothing wrong found."));
    }

    #[test]
    fn the_codemod_skill_and_those_that_point_to_new_tools_are_sound() {
        let d = tempfile::tempdir().expect("dir");
        for (name, text) in crate::builtin_skills::ALL {
            if ["codemod", "refactor", "performance-investigation"].contains(name) {
                write(d.path(), &format!("skills/{name}/SKILL.md"), text);
            }
        }
        let r = check(&src(d.path()), &[], &[]);
        assert_eq!((what(&r), r.skills), (Vec::<String>::new(), 3));
    }

    #[test]
    fn what_the_loader_drops_without_a_word_is_said() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "skills/bare/SKILL.md", "---\nname: bare\n---\nBody.\n");
        write(d.path(), "skills/Bad_Name/SKILL.md", "---\ndescription: x\n---\nBody.\n");
        write(d.path(), "skills/empty/readme.txt", "no SKILL.md here");
        write(d.path(), "agents/nodesc.md", "---\nname: nodesc\n---\nDo.\n");
        write(d.path(), "commands/blank.md", "---\ndescription: d\n---\n");
        let r = check(&src(d.path()), &[], &[]);
        let w = what(&r).join("\n");
        assert!(w.contains("no `description:` in its front matter"), "{w}");
        assert!(w.contains("Warning: \"Bad_Name\" loads here"), "{w}");
        assert!(w.contains("a skill folder with no SKILL.md"), "{w}");
        assert!(w.contains("so this one is never chosen"), "{w}");
        assert!(w.contains("a command with no prompt"), "{w}");
        assert!(r.errors() >= 3 && r.warnings() >= 2, "{w}");
    }

    #[test]
    fn a_taken_name_is_said_within_one_source_and_is_the_order_across_them() {
        let a = tempfile::tempdir().expect("dir");
        let b = tempfile::tempdir().expect("dir");
        for d in [&a, &b] {
            write(d.path(), "skills/deploy/SKILL.md", "---\nname: deploy\ndescription: Deploy\n---\nGo.\n");
        }
        let sources = vec![
            Source { label: "the project's".into(), dir: a.path().into() },
            Source { label: "built in".into(), dir: b.path().into() },
        ];
        let r = check(&sources, &[], &[]);
        assert_eq!(what(&r), Vec::<String>::new());
        assert_eq!(r.skills, 1, "the loader keeps one");
        write(a.path(), "skills/again/SKILL.md", "---\nname: deploy\ndescription: Deploy\n---\nGo.\n");
        write(a.path(), "agents/one.md", "---\nname: review\ndescription: d\n---\nGo.\n");
        write(a.path(), "agents/team/two.md", "---\nname: review\ndescription: d\n---\nGo.\n");
        write(a.path(), "agents/team/bare.md", "---\nname: bare\n---\nGo.\n");
        write(a.path(), "commands/git/pr.md", "---\ndescription: d\n---\n");
        let w = what(&check(&sources, &[], &[])).join("\n");
        assert!(w.contains("a skill named \"deploy\" is already taken"), "{w}");
        assert!(w.contains("a sub-agent named \"review\" is already taken"), "{w}");
        assert!(w.contains("so this one is never chosen"), "{w}");
        assert!(w.contains("a command with no prompt"), "{w}");
    }

    #[test]
    fn a_sub_agent_done_by_a_program_is_told_what_does_not_hold_it() {
        let d = tempfile::tempdir().expect("temp");
        write(
            d.path(),
            "agents/a.md",
            "---\ndescription: A\napp: ./run.sh\ntools: read_file\nminutes: soon\n---\nGo.\n",
        );
        let src = Source { label: "yours".into(), dir: d.path().to_path_buf() };
        let lib = crate::library::load(std::slice::from_ref(&src));
        assert_eq!((lib.agents[0].app.as_deref(), lib.agents[0].minutes), (Some("./run.sh"), None));
        assert!(lib.agents[0].is_the_persons());
        let mut r = Report::default();
        agents_of(&src, &mut r, &[], &[]);
        let said: Vec<&str> = r.findings.iter().map(|f| f.what.as_str()).collect();
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[0].contains("never started") && said[1].contains("tools of its own"), "{said:?}");
        // One the person's settings name is no fault; another is said, by its name.
        for (app, names) in [("helper", vec!["helper"]), ("other", vec!["helper"]), ("helper", vec![])] {
            write(d.path(), "agents/a.md", &format!("---\ndescription: A\napp: {app}\n---\nGo.\n"));
            let names: Vec<String> = names.into_iter().map(str::to_string).collect();
            let r = check_with(std::slice::from_ref(&src), &[], &names, &[]);
            let right = names.iter().any(|n| n == app);
            assert_eq!((r.errors(), r.warnings()), (0, usize::from(!right)), "{app}: {:?}", what(&r));
            assert!(right || what(&r)[0].contains(&format!("`app: {app}` names a program your own settings do not")));
        }
    }

    #[test]
    fn a_sub_agent_none_of_whose_tools_exist_is_an_error() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "agents/a.md", "---\ndescription: A\ntools: Read, Grep, Bash\n---\nGo.\n");
        write(d.path(), "agents/b.md", "---\ndescription: B\ntools: mcp__x__y\n---\nGo.\n");
        let r = check(&src(d.path()), &["read_file".into(), "grep".into()], &[]);
        assert_eq!((r.errors(), r.warnings()), (1, 0), "{:?}", what(&r));
        assert!(what(&r)[0].contains("it runs with no tools"), "{:?}", what(&r));
    }

    #[test]
    fn a_tool_that_is_not_there_and_a_name_that_differs_from_its_folder_are_warned() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "agents/a.md", "---\nname: a\ndescription: A\ntools: read_file, teleport\n---\nGo.\n");
        write(d.path(), "skills/folder/SKILL.md", "---\nname: other\ndescription: D\n---\nGo.\n");
        let r = check(&src(d.path()), &["read_file".into()], &[]);
        let w = what(&r).join("\n");
        assert!(w.contains("\"teleport\", which is not one a sub-agent is given"), "{w}");
        assert!(!w.contains("\"read_file\", which"), "{w}");
        assert!(w.contains("named \"other\" in its front matter but kept in the folder \"folder\""), "{w}");
        assert_eq!(r.errors(), 0, "{w}");
    }

    #[test]
    fn always_on_text_past_the_limit_is_said_and_measured() {
        let d = tempfile::tempdir().expect("dir");
        let long = "word ".repeat(DESCRIPTION_LIMIT);
        write(d.path(), "skills/wordy/SKILL.md", &format!("---\nname: wordy\ndescription: {long}\n---\nBody.\n"));
        for i in 0..40 {
            write(
                d.path(),
                &format!("skills/s{i}/SKILL.md"),
                &format!("---\nname: s{i}\ndescription: {}\n---\nBody.\n", "x".repeat(300)),
            );
        }
        let r = check(&src(d.path()), &[], &[]);
        let w = what(&r).join("\n");
        assert!(w.contains(&format!("past {DESCRIPTION_LIMIT}")), "{w}");
        assert!(w.contains("in every request (more than"), "{w}");
        assert!(r.always_on["skills"] > ALWAYS_ON_LIMIT, "{:?}", r.always_on);
    }

    #[test]
    fn a_file_the_loader_would_not_read_is_an_error() {
        let d = tempfile::tempdir().expect("dir");
        let big = format!("---\ndescription: d\n---\n{}", "x".repeat(210_000));
        write(d.path(), "skills/big/SKILL.md", &big);
        let r = check(&src(d.path()), &[], &[]);
        assert!(what(&r).join("\n").contains("the loader reads no file past 200000"));
    }

    #[test]
    fn instructions_are_measured_one_by_one_and_all_together() {
        let d = tempfile::tempdir().expect("dir");
        let of = |n: usize| Instruction { path: d.path().join("ARENA.md"), text: "x".repeat(n), more: 0 };
        let r = check(&[], &[], &[of(10_000)]);
        assert_eq!((r.always_on["instructions"], r.warnings()), (10_000, 1));
        let r = check(&[], &[], &[of(5_000), of(5_000)]);
        assert_eq!((r.warnings(), r.findings[0].path.as_path()), (1, Path::new("all together")));
    }
}
