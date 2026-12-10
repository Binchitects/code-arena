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

use crate::library::{Library, Source, front_matter};

/// The most characters of always-on text before it is said to be too much: the skills' lines, the sub-agents' lines
/// and the commands' lines each (what the loader puts in every request), and one instruction file.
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

/// Every file the loader reads under `sources`, checked, with the always-on size of what it makes.
///
/// `tools` are the names of the tools a sub-agent may list; an empty slice leaves that check out.
pub fn check(sources: &[Source], tools: &[String]) -> Report {
    let mut r = Report::default();
    let lib: Library = crate::library::load(sources);
    r.skills = lib.skills.len();
    r.agents = lib.agents.len();
    r.commands = lib.commands.iter().filter(|c| !c.path.as_os_str().is_empty()).count();

    // The skills' note, as the model reads it: a line for each of the project's and the person's.
    let skills_note = lib.skills_note().unwrap_or_default();
    r.always_on.insert("skills", skills_note.chars().count());
    let agents_note: usize =
        lib.agents.iter().map(|a| a.name.len() + a.description.lines().next().unwrap_or("").len() + 6).sum();
    r.always_on.insert("sub-agents", agents_note);

    let mut names: BTreeMap<String, PathBuf> = BTreeMap::new();
    for src in sources {
        skills_of(src, &mut r, &mut names);
        agents_of(src, &mut r, tools);
        commands_of(src, &mut r);
    }
    for (part, n) in r.always_on.clone() {
        if n > ALWAYS_ON_LIMIT {
            r.findings.push(Finding {
                level: Level::Warning,
                path: PathBuf::from(part),
                what: format!(
                    "{n} characters in every request (more than {ALWAYS_ON_LIMIT}): cut a line, or make it a skill the model loads when it needs it"
                ),
            });
        }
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

fn skills_of(src: &Source, r: &mut Report, names: &mut BTreeMap<String, PathBuf>) {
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
                level: Level::Error,
                path: file.clone(),
                what: format!("\"{name}\" is not a name the skill tool takes (lowercase letters, digits, dashes)"),
            });
        }
        if body.trim().is_empty() {
            r.findings.push(Finding {
                level: Level::Warning,
                path: file.clone(),
                what: "no instructions after the front matter".into(),
            });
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

fn agents_of(src: &Source, r: &mut Report, tools: &[String]) {
    let dir = src.dir.join("agents");
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let mut files: Vec<PathBuf> =
        rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "md")).collect();
    files.sort();
    for file in files {
        let Some(text) = read(&file, r) else { continue };
        let (fm, body) = front_matter(&text);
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
        let listed = fm.get("tools").filter(|_| !tools.is_empty());
        for t in listed.iter().flat_map(|l| l.split(',')).map(str::trim).filter(|t| !t.is_empty()) {
            if !tools.iter().any(|k| k.eq_ignore_ascii_case(t)) {
                r.findings.push(Finding {
                    level: Level::Warning,
                    path: file.clone(),
                    what: format!("lists the tool \"{t}\", which is not one of Code Arena's: it is ignored"),
                });
            }
        }
    }
}

fn commands_of(src: &Source, r: &mut Report) {
    let dir = src.dir.join("commands");
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    let mut files: Vec<PathBuf> =
        rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "md")).collect();
    files.sort();
    for file in files {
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

/// The always-on size of an instruction file (`ARENA.md`, `AGENTS.md`): said past the limit, since the whole file is
/// in every request.
pub fn instruction_file(path: &Path, r: &mut Report) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let n = text.chars().count();
    let name: &'static str = "instructions";
    *r.always_on.entry(name).or_insert(0) += n;
    if n > ALWAYS_ON_LIMIT {
        r.findings.push(Finding {
            level: Level::Warning,
            path: path.into(),
            what: format!("{n} characters, all of them in every request (more than {ALWAYS_ON_LIMIT}): keep what holds for every task, and make the rest a skill"),
        });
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
        let r = check(&src(d.path()), &["read_file".into(), "grep".into()]);
        assert_eq!(what(&r), Vec::<String>::new());
        assert_eq!((r.skills, r.agents, r.commands), (1, 1, 1));
        assert!(r.text().contains("Nothing wrong found."));
    }

    #[test]
    fn what_the_loader_drops_without_a_word_is_said() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "skills/bare/SKILL.md", "---\nname: bare\n---\nBody.\n");
        write(d.path(), "skills/Bad_Name/SKILL.md", "---\ndescription: x\n---\nBody.\n");
        write(d.path(), "skills/empty/readme.txt", "no SKILL.md here");
        write(d.path(), "agents/nodesc.md", "---\nname: nodesc\n---\nDo.\n");
        write(d.path(), "commands/blank.md", "---\ndescription: d\n---\n");
        let r = check(&src(d.path()), &[]);
        let w = what(&r).join("\n");
        assert!(w.contains("no `description:` in its front matter"), "{w}");
        assert!(w.contains("\"Bad_Name\" is not a name"), "{w}");
        assert!(w.contains("a skill folder with no SKILL.md"), "{w}");
        assert!(w.contains("so this one is never chosen"), "{w}");
        assert!(w.contains("a command with no prompt"), "{w}");
        assert!(r.errors() >= 4 && r.warnings() >= 1, "{w}");
    }

    #[test]
    fn a_second_skill_of_a_taken_name_is_said_skipped() {
        let a = tempfile::tempdir().expect("dir");
        let b = tempfile::tempdir().expect("dir");
        for d in [&a, &b] {
            write(d.path(), "skills/deploy/SKILL.md", "---\nname: deploy\ndescription: Deploy\n---\nGo.\n");
        }
        let sources = vec![
            Source { label: "the project's".into(), dir: a.path().into() },
            Source { label: "yours".into(), dir: b.path().into() },
        ];
        let r = check(&sources, &[]);
        let w = what(&r).join("\n");
        assert!(w.contains("already taken") && w.contains("this one is skipped"), "{w}");
        assert_eq!(r.skills, 1, "the loader keeps one");
    }

    #[test]
    fn a_tool_that_is_not_there_and_a_name_that_differs_from_its_folder_are_warned() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "agents/a.md", "---\nname: a\ndescription: A\ntools: read_file, teleport\n---\nGo.\n");
        write(d.path(), "skills/folder/SKILL.md", "---\nname: other\ndescription: D\n---\nGo.\n");
        let r = check(&src(d.path()), &["read_file".into()]);
        let w = what(&r).join("\n");
        assert!(w.contains("\"teleport\", which is not one of Code Arena's"), "{w}");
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
        let r = check(&src(d.path()), &[]);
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
        let r = check(&src(d.path()), &[]);
        assert!(what(&r).join("\n").contains("the loader reads no file past 200000"));
    }

    #[test]
    fn an_instruction_file_is_measured_as_always_on() {
        let d = tempfile::tempdir().expect("dir");
        write(d.path(), "ARENA.md", &"rule\n".repeat(2_000));
        let mut r = Report::default();
        instruction_file(&d.path().join("ARENA.md"), &mut r);
        assert_eq!(r.always_on["instructions"], 10_000);
        assert_eq!(r.warnings(), 1);
        instruction_file(&d.path().join("missing.md"), &mut r);
        assert_eq!(r.warnings(), 1);
    }
}
