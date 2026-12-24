//! How a project is checked, by the files that mark it: Cargo, npm, Go, pytest and unittest, .NET, Maven, Gradle.
//! One place for it: the check at a turn's end, the tests that a change reaches (`code_index::affected`), coverage,
//! the search for flaky tests and the window's Problems view all ask here. Of a repository with several projects the
//! one that counts is the nearest above the file that changed. Nothing is run here.
//!
//! Folders and files are named from the workspace's root, with `/` (the root itself is ""). A command is written for
//! the project's folder; [`in_folder`] puts the `cd` before it that the folder it runs from needs.

use std::path::Path;

use serde_json::Value;

pub mod known;
pub mod line;

/// What runs a project's tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    Cargo,
    /// `npm test`, with a runner of its own that takes files when one is known.
    Npm(Js),
    Go,
    Pytest,
    Unittest,
    Dotnet,
    Maven,
    Gradle,
}

/// The test runner a `package.json` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Js {
    Jest,
    Vitest,
    /// `node --test`.
    Node,
    Other,
}

/// A project: where it is, what runs its tests, and the command for all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The folder its commands run in.
    pub dir: String,
    /// The folder of the file that marks it (a crate of a workspace, a module of a build): `dir` or below it.
    pub own: String,
    pub runner: Runner,
    /// The command that runs every test.
    pub whole: String,
    /// A crate's name (Cargo).
    pub package: Option<String>,
}

const CASES: &str = "python3 -m unittest";
const PYTEST: &str = "python3 -m pytest -q";

fn text(root: &Path, dir: &str, name: &str) -> Option<String> {
    std::fs::read_to_string(root.join(dir).join(name)).ok()
}

fn is_file(root: &Path, dir: &str, name: &str) -> bool {
    root.join(dir).join(name).is_file()
}

/// `name` in `dir`, as a path from the root.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// The folder a file (or a folder) is in.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// A path below `dir`, from it; as it is when it is not below it.
pub fn below<'a>(dir: &str, path: &'a str) -> &'a str {
    if dir.is_empty() { path } else { path.strip_prefix(dir).and_then(|p| p.strip_prefix('/')).unwrap_or(path) }
}

/// `dir` and the folders above it, up to the root.
fn up(dir: &str) -> impl Iterator<Item = &str> {
    let mut next = Some(dir);
    std::iter::from_fn(move || {
        let d = next?;
        next = (!d.is_empty()).then(|| parent(d));
        Some(d)
    })
}

/// A word as a shell takes it whole: as it is where it holds nothing a shell reads, else in double quotes.
pub fn quoted(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:@%+=,".contains(c)) {
        return word.to_string();
    }
    let mut out = String::from("\"");
    for c in word.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// `command`, made for the folder `dir`, as it is run from `from`.
pub fn in_folder(dir: &str, from: &str, command: &str) -> String {
    if dir == from {
        return command.to_string();
    }
    let mut common = from;
    while !(common.is_empty() || dir == common || dir.starts_with(&format!("{common}/"))) {
        common = parent(common);
    }
    let climbs = below(common, from).split('/').filter(|p| !p.is_empty() && from != common).count();
    let mut way: Vec<&str> = vec![".."; climbs];
    if dir != common {
        way.push(below(common, dir));
    }
    format!("cd {} && {command}", quoted(&way.join("/")))
}

/// The project `dir` itself is marked as, or none. `top`: it is the workspace's root, where test files alone mark a
/// Python project (a folder of tests further down is a part of one).
fn at(root: &Path, dir: &str, top: bool) -> Option<Project> {
    let made = |runner, whole: &str| {
        Some(Project { dir: dir.into(), own: dir.into(), runner, whole: whole.into(), package: None })
    };
    if is_file(root, dir, "Cargo.toml") {
        return Some(cargo(root, dir));
    }
    if let Some(js) = text(root, dir, "package.json").and_then(|t| js_tests(&t)) {
        return made(Runner::Npm(js), "npm test --silent");
    }
    if is_file(root, dir, "go.mod") {
        return made(Runner::Go, "go test ./...");
    }
    let pyproject = text(root, dir, "pyproject.toml").unwrap_or_default();
    if is_file(root, dir, "pytest.ini") || pyproject.contains("pytest") || (top && is_file(root, dir, "conftest.py")) {
        return made(Runner::Pytest, PYTEST);
    }
    let marked = ["pyproject.toml", "setup.py", "setup.cfg", "tox.ini"].iter().any(|n| is_file(root, dir, n));
    if top || marked {
        let tests = python_tests(root, dir);
        if !tests.is_empty() {
            return if tests.iter().any(|t| for_pytest(t)) {
                made(Runner::Pytest, PYTEST)
            } else {
                made(Runner::Unittest, &cases_command(root, dir))
            };
        }
    }
    if dotnet_tests(root, dir) {
        return made(Runner::Dotnet, "dotnet test");
    }
    if is_file(root, dir, "pom.xml") {
        let own = is_file(root, dir, if cfg!(windows) { "mvnw.cmd" } else { "mvnw" });
        return made(Runner::Maven, if own { "./mvnw -q test" } else { "mvn -q test" });
    }
    if ["build.gradle", "build.gradle.kts"].iter().any(|n| is_file(root, dir, n)) {
        return Some(gradle(root, dir));
    }
    None
}

/// The project of the root, or none when nothing marks one.
pub fn of_root(root: &Path) -> Option<Project> {
    at(root, "", true)
}

/// The nearest project above a file (named from the root), or none.
pub fn nearest(root: &Path, file: &str) -> Option<Project> {
    up(parent(file)).find_map(|d| at(root, d, d.is_empty()))
}

/// A crate, its tests run from its workspace's folder when it is in one.
fn cargo(root: &Path, dir: &str) -> Project {
    let own = text(root, dir, "Cargo.toml").unwrap_or_default();
    let package = crate_name(&own);
    let whole = |both: bool| if both { "cargo test --workspace" } else { "cargo test" };
    // The workspace nearest above it that does not leave it out.
    let above = up(dir).find_map(|d| {
        let t = if d == dir { own.clone() } else { text(root, d, "Cargo.toml")? };
        let has = t.lines().any(|l| l.trim().starts_with("[workspace"));
        (has && !leaves_out(&t, below(d, dir))).then_some((d, crate_name(&t).is_some()))
    });
    let (at, both) = above.unwrap_or((dir, false));
    Project { dir: at.into(), own: dir.into(), runner: Runner::Cargo, whole: whole(both).into(), package }
}

/// `name = "…"` of a manifest's `[package]`.
fn crate_name(toml: &str) -> Option<String> {
    let mut within = false;
    for l in toml.lines().map(str::trim) {
        if l.starts_with('[') {
            within = l.starts_with("[package]");
        } else if within
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == "name"
        {
            return v.trim().trim_start_matches(['"', '\'']).split(['"', '\'']).next().map(str::to_string);
        }
    }
    None
}

/// Whether a workspace's `exclude` names a folder.
fn leaves_out(toml: &str, dir: &str) -> bool {
    let Some(at) = toml.lines().position(|l| l.trim_start().starts_with("exclude")) else { return false };
    let list = toml.lines().skip(at).collect::<Vec<_>>().join("\n");
    let list = list.split(']').next().unwrap_or("");
    list.split(['"', '\'']).skip(1).step_by(2).any(|x| {
        let x = x.trim_end_matches('/');
        !x.is_empty() && (dir == x || dir.starts_with(&format!("{x}/")))
    })
}

/// The runner of a `package.json` with a test script; none without one.
fn js_tests(package: &str) -> Option<Js> {
    let v: Value = serde_json::from_str(package).ok()?;
    let script = v["scripts"]["test"].as_str().filter(|t| !t.trim().is_empty() && !t.contains("no test specified"))?;
    let words = |w: &str| script.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).any(|x| x == w);
    Some(if words("vitest") {
        Js::Vitest
    } else if words("jest") {
        Js::Jest
    } else if words("node") && words("--test") {
        Js::Node
    } else {
        Js::Other
    })
}

/// The texts of the files named `test_*.py` in a folder and in its `tests` and `test` (one level down, no deeper).
fn python_tests(root: &Path, dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    for d in [dir.to_string(), join(dir, "tests"), join(dir, "test")] {
        let Ok(rd) = std::fs::read_dir(root.join(d)) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("test_") && n.ends_with(".py") && e.path().is_file() {
                out.push(std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
    }
    out
}

/// How unittest runs all tests of a folder. By itself it looks below the folder only into packages, so a `tests` with no
/// `__init__.py` is named to it: else it runs none, and up to Python 3.11 calls that a success.
fn cases_command(root: &Path, dir: &str) -> String {
    let has = |d: &str| {
        let files = std::fs::read_dir(root.join(d)).into_iter().flatten().flatten();
        files
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .any(|n| n.starts_with("test_") && n.ends_with(".py"))
    };
    let plain = |n: &&str| has(&join(dir, n)) && !is_file(root, &join(dir, n), "__init__.py");
    match ["tests", "test"].iter().find(|n| plain(n)) {
        Some(n) if !has(dir) => format!("{CASES} discover -s {n}"),
        _ => CASES.into(),
    }
}

/// A test file is written for pytest (plain functions, its fixtures or marks) and not for unittest alone.
fn for_pytest(t: &str) -> bool {
    !t.is_empty() && (t.contains("import pytest") || t.contains("from pytest") || !t.contains("unittest"))
}

/// A folder with a .NET solution, or a project that is a test project (`dotnet test` of any other ends well and
/// tests nothing).
fn dotnet_tests(root: &Path, dir: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(root.join(dir)) else { return false };
    rd.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.ends_with(".sln") || n.ends_with(".slnx") {
            return true;
        }
        [".csproj", ".fsproj", ".vbproj"].iter().any(|x| n.ends_with(x))
            && std::fs::read_to_string(e.path()).is_ok_and(|t| {
                let t = t.to_ascii_lowercase();
                ["microsoft.net.test.sdk", "xunit", "nunit", "mstest"].iter().any(|w| t.contains(w))
            })
    })
}

/// A Gradle build, run from its topmost folder.
fn gradle(root: &Path, dir: &str) -> Project {
    let marks = ["settings.gradle", "settings.gradle.kts", "gradlew"];
    let top = up(dir).find(|d| marks.iter().any(|m| is_file(root, d, m))).unwrap_or(dir);
    let whole = format!("{} test", gradle_program(root, top));
    Project { dir: top.into(), own: dir.into(), runner: Runner::Gradle, whole, package: None }
}

fn gradle_program(root: &Path, top: &str) -> &'static str {
    let own = is_file(root, top, if cfg!(windows) { "gradlew.bat" } else { "gradlew" });
    if own { "./gradlew" } else { "gradle" }
}

/// The names of a `cargo test` for a source file: the module its tests are in, or the target it is.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// A module of the crate's own tests; "" for the whole crate.
    Module(String),
    /// A file of `tests/`.
    Test(String),
    /// A program of `src/bin`.
    Bin(String),
}

/// What of a crate a file (named from the crate's folder) holds; none for one that is no target of its own.
fn target(file: &str) -> Option<Target> {
    let stem = file.strip_suffix(".rs")?;
    if let Some(t) = stem.strip_prefix("tests/") {
        return match t.split_once('/') {
            None => Some(Target::Test(t.into())),
            Some((dir, "main")) => Some(Target::Test(dir.into())),
            Some(_) => None,
        };
    }
    let src = stem.strip_prefix("src/")?;
    if let Some(b) = src.strip_prefix("bin/") {
        return Some(Target::Bin(b.split('/').next().unwrap_or(b).into()));
    }
    let src = src.strip_suffix("/mod").unwrap_or(src);
    Some(Target::Module(if matches!(src, "lib" | "main" | "mod") { String::new() } else { src.replace('/', "::") }))
}

/// The module of a test file that the file beside it takes in by its path (`#[path = "x_tests.rs"] mod tests;` in
/// `x.rs`), where `module` is what its own place would say. `file`: from the root.
fn by_path(root: &Path, file: &str, module: &str) -> Option<String> {
    let name = file.rsplit('/').next()?;
    let stem = name.strip_suffix(".rs")?;
    let of = stem.strip_suffix("_tests").or(stem.strip_suffix("_test"))?;
    let beside = text(root, parent(file), &format!("{of}.rs"))?;
    let (_, after) = beside.split_once(&format!("\"{name}\"]"))?;
    let named = after.split_once("mod ")?.1.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
    let above = module.strip_suffix(stem)?;
    Some(if matches!(of, "lib" | "main") { format!("{above}{named}") } else { format!("{above}{of}::{named}") })
}

impl Project {
    /// What of its crate a file holds (Cargo).
    fn target(&self, root: &Path, file: &str) -> Option<Target> {
        Some(match target(below(&self.own, file))? {
            Target::Module(m) => Target::Module(by_path(root, file, &m).unwrap_or(m)),
            t => t,
        })
    }

    /// The command that runs only the tests of these files (named from the root), for the project's folder. None:
    /// its runner takes no files, or none of them is one it can be given.
    pub fn narrow(&self, root: &Path, files: &[String]) -> Option<String> {
        let here: Vec<String> = files.iter().map(|f| below(&self.dir, f).to_string()).collect();
        let list = |v: &[String]| v.iter().map(|f| quoted(f)).collect::<Vec<_>>().join(" ");
        let stems = || {
            let mut s: Vec<String> = here
                .iter()
                .map(|f| f.rsplit('/').next().unwrap_or(f).split('.').next().unwrap_or("").to_string())
                .collect();
            s.dedup();
            s
        };
        if files.is_empty() {
            return None;
        }
        Some(match self.runner {
            Runner::Cargo => {
                let package = self.package.as_deref()?;
                let run = format!("cargo test -p {}", quoted(package));
                let (mut modules, mut tests) = (Vec::new(), Vec::new());
                for t in files.iter().filter_map(|f| self.target(root, f)) {
                    match t {
                        Target::Module(m) => modules.push(m),
                        Target::Test(t) => tests.push(format!("--test {}", quoted(&t))),
                        Target::Bin(b) => tests.push(format!("--bin {}", quoted(&b))),
                    }
                }
                let unit = match modules.as_slice() {
                    [] => None,
                    m if m.iter().any(String::is_empty) => return Some(run),
                    [one] => Some(format!("{run} {one}::")),
                    m => Some(format!("{run} -- {}", m.iter().map(|m| format!("{m}::")).collect::<Vec<_>>().join(" "))),
                };
                let files = (!tests.is_empty()).then(|| format!("{run} {}", tests.join(" ")));
                let all: Vec<String> = unit.into_iter().chain(files).collect();
                if all.is_empty() {
                    return None;
                }
                all.join(" && ")
            }
            Runner::Npm(Js::Jest) => format!("npx --no-install jest {}", list(&here)),
            Runner::Npm(Js::Vitest) => format!("npx --no-install vitest run {}", list(&here)),
            Runner::Npm(Js::Node) => format!("node --test {}", list(&here)),
            Runner::Npm(Js::Other) => return None,
            Runner::Go => {
                let mut dirs: Vec<String> = here.iter().map(|f| go_package(f)).collect();
                dirs.sort();
                dirs.dedup();
                format!("go test {}", list(&dirs))
            }
            Runner::Pytest => format!("{PYTEST} {}", list(&here)),
            Runner::Unittest => format!("{CASES} {}", list(&here)),
            Runner::Dotnet => {
                let any = stems().iter().map(|s| format!("FullyQualifiedName~{s}")).collect::<Vec<_>>().join("|");
                format!("dotnet test --filter {}", quoted(&any))
            }
            Runner::Maven => format!("{} -Dtest={}", self.whole, stems().join(",")),
            Runner::Gradle => {
                let task = below(&self.dir, &self.own).replace('/', ":");
                let task = if self.own == self.dir { "test".into() } else { format!(":{task}:test") };
                let tests = stems().iter().map(|s| format!("--tests {}", quoted(s))).collect::<Vec<_>>().join(" ");
                format!("{} {task} {tests}", gradle_program(root, &self.dir))
            }
        })
    }

    /// The command that runs one test, by its file (from the root) and its name: qualified with `::`, or for a
    /// JavaScript test its own words. It runs each time it is asked: no result kept from before stands in for it.
    pub fn one(&self, root: &Path, file: &str, name: &str) -> Option<String> {
        let here = below(&self.dir, file);
        let plain = name.rsplit("::").next().unwrap_or(name);
        let class = name.rsplit_once("::").map(|(c, _)| c.rsplit("::").next().unwrap_or(c));
        let member = |mark: &str| class.map_or(plain.to_string(), |c| format!("{c}{mark}{plain}"));
        Some(match self.runner {
            Runner::Cargo => {
                let run = format!("cargo test -p {}", quoted(self.package.as_deref()?));
                match self.target(root, file)? {
                    Target::Module(m) if m.is_empty() => format!("{run} -- --exact {}", quoted(name)),
                    Target::Module(m) => format!("{run} -- --exact {}", quoted(&format!("{m}::{name}"))),
                    Target::Test(t) => format!("{run} --test {} -- --exact {}", quoted(&t), quoted(name)),
                    Target::Bin(b) => format!("{run} --bin {} -- --exact {}", quoted(&b), quoted(name)),
                }
            }
            Runner::Npm(Js::Jest) => {
                format!("npx --no-install jest {} -t {}", quoted(here), quoted(&regex::escape(name)))
            }
            Runner::Npm(Js::Vitest) => {
                format!("npx --no-install vitest run {} -t {}", quoted(here), quoted(&regex::escape(name)))
            }
            Runner::Npm(Js::Node) => {
                // The name whole, for `adds` is in `adds two`. Its end is where no character follows: a shell reads `$`.
                let whole = format!("^{}(?![^])", regex::escape(name));
                format!("node --test --test-name-pattern {} {}", quoted(&whole), quoted(here))
            }
            Runner::Npm(Js::Other) => return None,
            // Its name goes in single quotes, so it is held to what a Go name is. `\b`, not `$`, which a shell reads.
            Runner::Go if !plain.chars().all(|c| c.is_alphanumeric() || c == '_') => return None,
            // Without -v it says of a skipped test only that all is well.
            Runner::Go => {
                format!("go test {} -v -count=1 -run {}", quoted(&go_package(here)), format_args!("'^{plain}\\b'"))
            }
            Runner::Pytest => format!("{PYTEST} {}", quoted(&format!("{here}::{name}"))),
            Runner::Unittest => {
                let module = here.strip_suffix(".py").unwrap_or(here).replace('/', ".");
                format!("{CASES} {}", quoted(&format!("{module}.{}", name.replace("::", "."))))
            }
            Runner::Dotnet => {
                format!("dotnet test --filter {}", quoted(&format!("FullyQualifiedName~{}", member("."))))
            }
            Runner::Maven => format!("{} -Dtest={}", self.whole, quoted(&member("#"))),
            Runner::Gradle => {
                let task = below(&self.dir, &self.own).replace('/', ":");
                let pre = if self.own == self.dir { String::new() } else { format!(":{task}:") };
                let program = gradle_program(root, &self.dir);
                format!("{program} {pre}cleanTest {pre}test --tests {}", quoted(&member(".")))
            }
        })
    }
}

/// The package of a Go file, as `go test` takes it.
fn go_package(file: &str) -> String {
    match parent(file) {
        "" => ".".into(),
        d => format!("./{d}"),
    }
}

/// The build, type check or linter that the root's files call for, for the Problems view (its output names places in
/// the code; a test run's does not): the first found of a .NET solution or project, a TypeScript project, an npm
/// `lint` script, a Cargo package, a Go module, a Python project.
pub fn problems(root: &Path) -> Option<String> {
    let has = |name: &str| root.join(name).is_file();
    let names: Vec<String> = std::fs::read_dir(root)
        .map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let dotnet = [".sln", ".slnx", ".csproj", ".fsproj", ".vbproj"];
    if names.iter().any(|n| dotnet.iter().any(|x| n.ends_with(x))) {
        return Some("dotnet build".into());
    }
    if has("tsconfig.json") {
        return Some("npx --no-install tsc --noEmit --pretty false -p .".into());
    }
    let lint = text(root, "", "package.json")
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|p| p["scripts"]["lint"].is_string());
    if lint {
        return Some("npm run --silent lint".into());
    }
    if has("Cargo.toml") {
        return Some("cargo check --message-format=short".into());
    }
    if has("go.mod") {
        return Some("go vet ./...".into());
    }
    if ["pyproject.toml", "ruff.toml", ".ruff.toml", "setup.py", "setup.cfg", "requirements.txt"].iter().any(|n| has(n))
    {
        return Some("ruff check --output-format=concise .".into());
    }
    None
}

#[cfg(test)]
mod tests;
