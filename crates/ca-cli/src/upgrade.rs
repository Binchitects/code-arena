//! `/upgrade [PACKAGE]` and `code-arena upgrade [PACKAGE] [--list]`: first the facts, for which no model is asked: what
//! the lock files hold, what the installed tools say is newer or has an advisory, and where the code uses it. Then,
//! without `--list`, the work (`work`): in a git worktree, a package at a time, the project's check after each.

mod locks;
mod tools;
mod work;

use std::path::Path;

use ca_llm::money::Money;
use ca_tools::code_index::CodeIndex;
use locks::{Package, Program, Read, is_name};

use crate::aside::{Desk, Ended, flags};
use crate::best::{Row, columns};
use crate::cost;
use crate::forge::visible;

const HOW: &str = "/upgrade [PACKAGE] [--list] [--max-cost N]: what this project depends on and what is out of date or has an advisory; then, without --list, each is upgraded in a copy of the folder with the project's check after it, and you are asked before anything comes into the folder.";

/// The most packages a table shows, and the most places of one package.
const ROWS: usize = 60;
const PLACES: usize = 40;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Asked {
    /// Only this one.
    pub package: Option<String>,
    /// The facts and no more.
    pub list: bool,
    pub most: Option<Money>,
}

impl Asked {
    pub fn read(words: &str) -> Result<Asked, String> {
        let mut a = Asked::default();
        let rest = flags(words, |word, next| {
            match word {
                "" => return Ok(0),
                "--list" => a.list = true,
                "--max-cost" => {
                    a.most = Some(cost::amount(next, "--max-cost")?);
                    return Ok(2);
                }
                w if a.package.is_none() && !w.starts_with('-') => a.package = Some(w.to_string()),
                _ => return Err(HOW.into()),
            }
            Ok(1)
        })?;
        if rest.is_empty() { Ok(a) } else { Err(HOW.into()) }
    }
}

/// A package with all that is known of it.
#[derive(Debug, Clone)]
struct Fact {
    package: Package,
    said: tools::Said,
    /// The files of the code that use it.
    files: Vec<String>,
}

impl Fact {
    /// Something says that it should be upgraded.
    fn is_due(&self) -> bool {
        self.said.latest.is_some() || !self.said.advisories.is_empty()
    }
}

/// The names a package goes by in the code.
fn names_in_code(p: &Package) -> Vec<String> {
    // Those whose module is called otherwise than the package.
    const OTHER: &[(&str, &str)] = &[
        ("attrs", "attr"),
        ("beautifulsoup4", "bs4"),
        ("opencv-python", "cv2"),
        ("pillow", "PIL"),
        ("protobuf", "google.protobuf"),
        ("psycopg2-binary", "psycopg2"),
        ("pyjwt", "jwt"),
        ("python-dateutil", "dateutil"),
        ("python-dotenv", "dotenv"),
        ("pyyaml", "yaml"),
        ("scikit-learn", "sklearn"),
    ];
    match p.program {
        Program::Cargo => vec![p.name.replace('-', "_")],
        Program::Python => {
            let other = OTHER.iter().filter(|(n, _)| is_name(Program::Python, n, &p.name)).map(|(_, m)| m.to_string());
            other.chain([p.name.to_lowercase().replace('-', "_"), p.name.replace('-', "_")]).collect()
        }
        _ => vec![p.name.clone()],
    }
}

/// The files of a language that may use a program's packages.
fn may_use(program: Program, path: &str) -> bool {
    let ends: &[&str] = match program {
        Program::Cargo => &["rs"],
        Program::Go => &["go"],
        Program::Python => &["py", "pyi"],
        Program::Npm => &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte"],
    };
    path.rsplit_once('.').is_some_and(|(_, e)| ends.contains(&e))
}

/// The files that use it, by the code index: those that import it and, for a crate, those that name it.
fn uses(index: &CodeIndex, p: &Package) -> Vec<String> {
    let names = names_in_code(p);
    let part_of = |import: &str, name: &str| {
        import == name || import.strip_prefix(name).is_some_and(|rest| rest.starts_with(['/', '.', ':', ' ', '{']))
    };
    let mut all: Vec<String> = index.with(|files| {
        files
            .iter()
            .filter(|(path, _)| may_use(p.program, path))
            .filter(|(_, e)| {
                names.iter().any(|n| {
                    e.imports.iter().any(|i| part_of(i, n))
                        || p.program == Program::Cargo && e.names.binary_search(n).is_ok()
                })
            })
            .map(|(path, _)| path.clone())
            .collect()
    });
    all.sort();
    all
}

/// Each line of those files that names it, as `path:line  text`.
fn places(root: &Path, p: &Package, files: &[String]) -> Vec<String> {
    let names = names_in_code(p);
    let mut out = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(root.join(f)) else { continue };
        for (n, line) in text.lines().enumerate().filter(|(_, l)| names.iter().any(|n| has_word(l, n))) {
            out.push(format!("{f}:{}  {}", n + 1, line.trim().chars().take(120).collect::<String>()));
        }
    }
    out
}

/// Whether `line` has `word` with no part of a name before or after it.
fn has_word(line: &str, word: &str) -> bool {
    let in_name = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(word).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(in_name)
            && !line[at + word.len()..].chars().next().is_some_and(in_name)
    })
}

fn table(facts: &[Fact]) -> String {
    let head: Row = ["package", "by", "have", "newest", "used in", "advisories"].map(String::from).to_vec();
    let mut rows = vec![head];
    for f in facts.iter().take(ROWS) {
        let used = match (f.files.len(), f.package.direct) {
            (0, false) => "by others".to_string(),
            (1, _) => "1 file".into(),
            (n, _) => format!("{n} files"),
        };
        rows.push(vec![
            f.package.name.clone(),
            f.package.program.name().into(),
            if f.package.version.is_empty() { "not held".into() } else { f.package.version.clone() },
            f.said.latest.clone().unwrap_or_else(|| "-".into()),
            used,
            if f.said.advisories.is_empty() { "-".into() } else { f.said.advisories.join("; ") },
        ]);
    }
    let mut out = columns(&rows);
    if facts.len() > ROWS {
        out.push_str(&format!("\nand {} more: name one to see it", facts.len() - ROWS));
    }
    out
}

/// What was said of a package, for the version held: where nothing is installed npm names each package, also one whose
/// newest version is the one in the lock file.
fn said_of(said: &tools::Said, p: &Package) -> tools::Said {
    let newer = said.latest.clone().filter(|v| v.trim_start_matches('v') != p.version.trim_start_matches('v'));
    tools::Said { latest: newer, advisories: said.advisories.clone() }
}

/// What is known, in words, and the packages that are due (or the one asked for).
async fn facts(asked: &Asked, desk: &mut Desk<'_>, held: &Read) -> Result<(String, Vec<Fact>), String> {
    let crew = desk.crew()?;
    let root = crew.ctx.workspace.root().to_path_buf();
    let of_it = |p: &Package| asked.package.as_ref().is_none_or(|n| is_name(p.program, &p.name, n));
    if let Some(n) = asked.package.as_ref().filter(|_| !held.packages.iter().any(of_it)) {
        return Err(format!("{n} is in none of this project's lock files ({}).", held.files.join(", ")));
    }
    let ui = desk.ui;
    let path = crate::pull_request::search_path();
    let (said, not) = tools::ask(&crew, held, &path, &desk.stop, &|l| ui.say(&ui.dim(l))).await;
    if desk.stop.asked() {
        return Err("Stopped: nothing was changed.".into());
    }
    let index = ca_tools::code_index::shared(&root, Some(&desk.app.paths.data));
    let synced = index.clone();
    let _ = tokio::task::spawn_blocking(move || synced.sync(None)).await;
    let about = |p: &Package| {
        let mine = said.iter().find(|((program, n), _)| *program == p.program && is_name(p.program, n, &p.name));
        mine.map(|(_, s)| said_of(s, p)).unwrap_or_default()
    };
    let mut all: Vec<Fact> = held
        .packages
        .iter()
        .filter(|p| of_it(p))
        .map(|p| Fact { said: about(p), files: vec![], package: p.clone() })
        // Of what others bring only what has an advisory: it moves with them.
        .filter(|f| asked.package.is_some() || f.package.direct || !f.said.advisories.is_empty())
        .collect();
    all.iter_mut().for_each(|f| f.files = uses(&index, &f.package));
    // What is due first, the advisories before the rest.
    all.sort_by_key(|f| (f.said.advisories.is_empty(), f.said.latest.is_none()));
    let mut out = format!("Read: {}.\n\n{}", held.files.join(", "), table(&all));
    if asked.package.is_some() {
        for f in &all {
            let places = places(&root, &f.package, &f.files);
            out.push_str(&format!("\n\n{} {} is used in {} lines:", f.package.name, f.package.version, places.len()));
            places.iter().take(PLACES).for_each(|p| out.push_str(&format!("\n  {p}")));
            if places.len() > PLACES {
                out.push_str(&format!("\n  and {} more", places.len() - PLACES));
            }
        }
    }
    if !not.is_empty() {
        out.push_str(&format!("\n\nNot known, since these said nothing:\n  {}", not.join("\n  ")));
    }
    Ok((out, due(all, asked.package.is_some())))
}

/// Those to be upgraded: the direct ones that are due, or the one that was `named`. Where others hold a version of that
/// one too, it is the project's own that is meant.
fn due(all: Vec<Fact>, named: bool) -> Vec<Fact> {
    let direct = all.iter().any(|f| f.package.direct);
    all.into_iter()
        .filter(|f| if named { f.package.direct || !direct } else { f.is_due() && f.package.direct })
        .collect()
}

pub async fn run(asked: Asked, desk: &mut Desk<'_>) -> Result<Ended, String> {
    let root = desk.p.agent.ctx.workspace.root().to_path_buf();
    let held = locks::read(&root);
    let mut before = held.troubles.iter().chain(&held.left_out).map(|t| format!("{t}\n")).collect::<String>();
    if held.files.is_empty() {
        before.push_str("This folder has no lock file that can be read (Cargo.lock, package-lock.json, go.mod, requirements.txt, poetry.lock, uv.lock).");
        return Err(before);
    }
    let (said, due) = facts(&asked, desk, &held).await?;
    let said = before + &said;
    if asked.list {
        return Ok(Ended::ok(said));
    }
    if due.is_empty() {
        return Ok(Ended::ok(format!(
            "{said}\n\nNothing is known to be due, so nothing was upgraded. Name a package to have it upgraded all the same."
        )));
    }
    if let Some(why) = desk.no_model().await {
        return Err(format!("{said}\n\n{why}"));
    }
    desk.ui.say(&visible(&said));
    let _limited = desk.limit(asked.most)?;
    work::run(due, desk).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_and_flags_in_any_order() {
        assert_eq!(Asked::read(""), Ok(Asked::default()));
        for words in ["serde --list", "--list serde"] {
            let a = Asked::read(words).expect("read");
            assert_eq!((a.package.as_deref(), a.list), (Some("serde"), true));
        }
        assert_eq!(Asked::read("serde tokio"), Err(HOW.into()));
        assert_eq!(Asked::read("--all"), Err(HOW.into()));
    }

    #[test]
    fn a_named_package_is_upgraded_once_though_others_hold_another_of_it() {
        let fact = |version: &str, direct| Fact {
            package: Package { program: Program::Cargo, name: "rand".into(), version: version.into(), direct },
            said: tools::Said::default(),
            files: vec![],
        };
        let of = |all, named| due(all, named).into_iter().map(|f| f.package.version).collect::<Vec<_>>();
        assert_eq!(of(vec![fact("0.8.5", true), fact("0.9.0", false)], true), ["0.8.5"]);
        assert_eq!(of(vec![fact("0.9.0", false)], true), ["0.9.0"]);
        assert!(of(vec![fact("0.8.5", true)], false).is_empty());
    }

    #[test]
    fn a_package_at_its_newest_in_the_lock_file_is_not_due() {
        let of = |held: &str| {
            let package =
                Package { program: Program::Npm, name: "left-pad".into(), version: held.into(), direct: true };
            let said = tools::Said { latest: Some("1.3.0".into()), advisories: vec![] };
            Fact { said: said_of(&said, &package), files: vec![], package }.is_due()
        };
        assert!(!of("1.3.0"));
        assert!(of("1.2.0"));
    }

    #[test]
    fn uses_are_found_by_what_the_code_calls_it() {
        let d = tempfile::tempdir().expect("temp");
        for (name, text) in [
            ("a.rs", "fn a() {\n    let v = serde_json::json!({});\n}\n"),
            ("b.py", "import yaml\nfrom flask_cors import CORS\n"),
            ("c.ts", "import { x } from '@a/b/deep';\nimport y from 'left-pad';\nconst leftpad = 1;\n"),
            ("d.go", "package d\n\nimport (\n\t\"example.com/one/v2/sub\"\n)\n"),
        ] {
            std::fs::write(d.path().join(name), text).expect("write");
        }
        let index = CodeIndex::new(d.path(), None);
        index.sync(None);
        for (program, name, file) in [
            (Program::Cargo, "serde-json", Some("a.rs")),
            (Program::Cargo, "serde", None),
            (Program::Python, "PyYAML", Some("b.py")),
            (Program::Python, "flask", None),
            (Program::Python, "Flask-Cors", Some("b.py")),
            (Program::Npm, "@a/b", Some("c.ts")),
            (Program::Npm, "left", None),
            (Program::Go, "example.com/one/v2", Some("d.go")),
        ] {
            let p = Package { program, name: name.into(), version: "1".into(), direct: true };
            assert_eq!(uses(&index, &p), file.map(String::from).into_iter().collect::<Vec<_>>(), "{name}");
        }
        let p = Package { program: Program::Cargo, name: "serde-json".into(), version: "1".into(), direct: true };
        assert_eq!(places(d.path(), &p, &["a.rs".into()]), ["a.rs:2  let v = serde_json::json!({});"]);
    }
}
